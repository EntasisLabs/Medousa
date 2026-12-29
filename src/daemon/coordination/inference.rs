//! Resolve native routes and negotiate external settings before the first prompt.
use super::LaunchRejected;
use crate::model_capability_registry::{registry, types::ModelCatalogListQuery};
use anyhow::Result;
use medousa_acp_client::coordination::store::handoff::{NativeCoderRoute, PeerInference};
use medousa_types::AgentSessionConfigOption as OptionSpec;
use serde_json::{Value, json};

pub(super) fn native_models(provider: &str, current: &str) -> Value {
    let models = registry()
        .list_catalog(ModelCatalogListQuery {
            provider: Some(provider.to_owned()),
            ..Default::default()
        })
        .models;
    let eligible = models
        .iter()
        .filter(|m| m.supports_tool_calling != Some(false) && m.model_id.len() <= 256);
    let count = eligible.clone().count();
    let choices: Vec<_> = eligible
        .take(64)
        .map(|m| {
            let capability = registry().reasoning(provider, &m.model_id);
            json!({"model":m.model_id, "reasoning_efforts":capability.levels,
               "default_effort":capability.default_level})
        })
        .collect();
    json!({"provider":provider,"current_model":current,"models":choices,"truncated":count > choices.len()})
}

pub(super) fn validate_native(
    provider: &str,
    current: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<()> {
    let target = model.unwrap_or(current);
    if target != current
        && !registry()
            .list_catalog(ModelCatalogListQuery {
                provider: Some(provider.to_owned()),
                q: Some(target.to_owned()),
                ..Default::default()
            })
            .models
            .iter()
            .any(|m| m.model_id == target && m.supports_tool_calling != Some(false))
    {
        return Err(LaunchRejected(format!("Model is not in the {provider} tool catalog. Use cognition_peer_discover or omit model.")).into());
    }
    if let Some(level) = effort
        && !registry().reasoning(provider, target).accepts(level)
    {
        return Err(LaunchRejected(format!(
            "Unsupported reasoning_effort for {target}. Use an advertised level or omit it."
        ))
        .into());
    }
    Ok(())
}

pub(super) fn apply_native(
    route: &mut NativeCoderRoute,
    model: Option<&str>,
    effort: Option<&str>,
) {
    if let Some(model) = model {
        if model != route.model {
            route.reasoning_effort = crate::reasoning_effort::REASONING_EFFORT_DEFAULT.into();
        }
        route.model = model.to_owned();
        // Pin every stage, including final_response, without changing role policies.
        for role in medousa_types::StageRoutingMatrix::roles() {
            if let Some(stage) = route.stage_routing.get_mut(role) {
                stage.provider.clone_from(&route.provider);
                stage.model.clone_from(&route.model);
                stage.fallback_chain.clear();
            }
        }
    }
    if let Some(effort) = effort {
        route.reasoning_effort = crate::reasoning_effort::normalize_reasoning_effort_value(effort);
    }
}

pub(super) fn native_snapshot(route: &NativeCoderRoute) -> PeerInference {
    PeerInference {
        provider: Some(route.provider.clone()),
        model: Some(route.model.clone()),
        reasoning_effort: crate::reasoning_effort::normalize_reasoning_effort(
            &route.reasoning_effort,
        ),
    }
}

fn option<'a>(options: &'a [OptionSpec], key: &str) -> Option<&'a OptionSpec> {
    let category = if key == "model" {
        "model"
    } else {
        "thought_level"
    };
    options
        .iter()
        .find(|o| o.kind == "select" && o.id == key)
        .or_else(|| {
            options
                .iter()
                .find(|o| o.kind == "select" && o.category.as_deref() == Some(category))
        })
}

fn current(options: &[OptionSpec], key: &str) -> Option<String> {
    option(options, key)?
        .current_value
        .as_str()
        .filter(|v| v.len() <= 256)
        .map(str::to_owned)
}

fn choices<'a>(options: &'a [OptionSpec], key: &str) -> Vec<&'a str> {
    option(options, key)
        .into_iter()
        .flat_map(|o| &o.options)
        .filter_map(|c| c.value.as_str())
        .filter(|v| v.len() <= 256)
        .take(48)
        .collect()
}

pub(in crate::daemon) fn external_catalog(options: &[OptionSpec]) -> Value {
    json!({"models":choices(options,"model"), "current_model":current(options,"model"),
        "current_model_efforts":choices(options,"reasoning_effort")})
}

pub(super) fn external_snapshot(options: &[OptionSpec]) -> PeerInference {
    PeerInference {
        provider: None,
        model: current(options, "model"),
        reasoning_effort: current(options, "reasoning_effort"),
    }
}

/// A model change can replace the effort menu and reset the selected effort.
/// Check the returned values again after both settings have been negotiated.
pub(in crate::daemon) async fn configure_external<F, Fut>(
    mut options: Vec<OptionSpec>,
    model: Option<&str>,
    effort: Option<&str>,
    mut set: F,
) -> Result<Vec<OptionSpec>>
where
    F: FnMut(String, String) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<OptionSpec>>>,
{
    let requested = [("model", model), ("reasoning_effort", effort)];
    for (key, value) in requested {
        let Some(value) = value else { continue };
        let setting = option(&options, key)
            .filter(|o| o.options.iter().any(|c| c.value.as_str() == Some(value)))
            .ok_or_else(|| {
                LaunchRejected(format!(
                    "Unavailable {key}. Advertised choices: {:?}",
                    choices(&options, key)
                ))
            })?;
        if setting.current_value.as_str() != Some(value) {
            options = set(setting.id.clone(), value.to_owned()).await?;
        }
        if current(&options, key).as_deref() != Some(value) {
            return Err(LaunchRejected(format!("Runtime did not confirm {key}")).into());
        }
    }
    for (key, value) in requested {
        if value.is_some() && current(&options, key).as_deref() != value {
            return Err(LaunchRejected(format!("Runtime changed the selected {key}")).into());
        }
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use medousa_types::StageRoutingMatrix;

    #[test]
    fn native_defaults_are_preserved_and_explicit_choices_pin_every_stage() {
        let mut route = NativeCoderRoute {
            provider: "openai-codex".into(),
            model: "lead".into(),
            response_depth_mode: "normal".into(),
            reasoning_effort: "high".into(),
            stage_routing: StageRoutingMatrix::default_for("other", "custom"),
        };
        route
            .stage_routing
            .final_response
            .fallback_chain
            .push("surprise".into());
        let parent = route.clone();
        apply_native(&mut route, None, None);
        assert_eq!(route, parent);
        apply_native(&mut route, None, Some("low"));
        assert_eq!(route.stage_routing, parent.stage_routing);
        assert_eq!(route.reasoning_effort, "low");
        apply_native(&mut route, Some("worker"), None);
        assert_eq!(native_snapshot(&route).reasoning_effort, None);
        for role in StageRoutingMatrix::roles() {
            let stage = route.stage_routing.get(role).unwrap();
            assert_eq!(stage.provider, "openai-codex");
            assert_eq!(stage.model, "worker");
            assert!(stage.fallback_chain.is_empty());
            assert_eq!(
                stage.policy_profile,
                parent.stage_routing.get(role).unwrap().policy_profile
            );
        }
        apply_native(&mut route, Some("worker"), Some("medium"));
        assert_eq!(
            native_snapshot(&route).reasoning_effort.as_deref(),
            Some("medium")
        );
    }

    #[test]
    fn unsupported_native_effort_is_a_prelaunch_rejection() {
        let error = validate_native("openai", "gpt-4o", None, Some("high")).unwrap_err();
        assert!(error.is::<LaunchRejected>());
        assert!(validate_native("openai", "gpt-4o", None, None).is_ok());
    }

    fn menu(model: &str, effort: &str) -> Vec<OptionSpec> {
        let other = if model == "lead" { "high" } else { "low" };
        serde_json::from_value(json!([
            {"id":"vendor-model","type":"select","category":"model","name":"Model","currentValue":model,
             "options":[{"value":"lead","name":"Lead"},{"value":"worker","name":"Worker"}]},
            {"id":"reasoning_effort","type":"select","name":"Reasoning","currentValue":effort,
             "options":[{"value":"medium","name":"Medium"},{"value":other,"name":"Other"}]}
        ])).unwrap()
    }

    #[tokio::test]
    async fn external_updates_model_first_and_uses_its_new_effort_options() {
        let mut calls = Vec::new();
        let options = configure_external(
            menu("lead", "high"),
            Some("worker"),
            Some("low"),
            |key, value| {
                calls.push((key, value));
                std::future::ready(Ok(menu(
                    "worker",
                    if calls.len() == 1 { "medium" } else { "low" },
                )))
            },
        )
        .await
        .unwrap();
        assert_eq!(
            calls,
            [
                ("vendor-model".into(), "worker".into()),
                ("reasoning_effort".into(), "low".into())
            ]
        );
        let effective = external_snapshot(&options);
        assert_eq!(effective.model.as_deref(), Some("worker"));
        assert_eq!(effective.reasoning_effort.as_deref(), Some("low"));
    }

    #[tokio::test]
    async fn external_defaults_do_not_write_and_unavailable_choices_fail_closed() {
        for (model, effort, success) in [
            (None, None, true),
            (Some("lead"), Some("high"), true),
            (Some("unknown"), None, false),
            (None, Some("low"), false),
        ] {
            let result = configure_external(menu("lead", "high"), model, effort, |_, _| async {
                panic!("unexpected configuration write")
            })
            .await;
            assert_eq!(result.is_ok(), success);
        }
        let unsupported =
            configure_external(vec![], Some("worker"), None, |_, _| async { panic!() })
                .await
                .unwrap_err();
        assert!(unsupported.is::<LaunchRejected>());
        let unknown = configure_external(vec![], None, None, |_, _| async { panic!() })
            .await
            .unwrap();
        assert_eq!(external_snapshot(&unknown).model, None);
    }

    #[tokio::test]
    async fn external_checks_final_readback_and_keeps_transport_errors_uncertain() {
        let wrong = configure_external(
            menu("lead", "high"),
            Some("worker"),
            Some("low"),
            |key, _| async move {
                Ok(if key == "vendor-model" {
                    menu("worker", "medium")
                } else {
                    menu("lead", "low")
                })
            },
        )
        .await
        .unwrap_err();
        assert!(wrong.is::<LaunchRejected>());
        let uncertain =
            configure_external(menu("lead", "high"), Some("worker"), None, |_, _| async {
                anyhow::bail!("connection lost")
            })
            .await
            .unwrap_err();
        assert!(!uncertain.is::<LaunchRejected>());
    }
}
