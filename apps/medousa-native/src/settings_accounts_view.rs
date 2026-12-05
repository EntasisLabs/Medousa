//! The active connection stays visible. Choosing another account and signing
//! in are separate disclosures inside the same provider card.
use super::*;
use medousa_types::{ChatGptAuthMethod as Method, ChatGptOAuthStatusResponse as Status};
use rndr_ui::controls::ButtonVariant;

const CHATGPT_LOGO: u64 = 0x4347_5054_4c4f_474f;
const GITHUB_LOGO: u64 = 0x4748_5542_4c4f_474f;
#[derive(Default)]
struct LogosLoaded(std::collections::HashSet<u64>);

struct Header<'a> {
    title: &'a str,
    detail: &'a str,
    state: &'a str,
    connected: bool,
    logo: Option<(u64, &'static [u8])>,
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::CodexLegacy => "Codex legacy",
        Method::Registered => "ChatGPT preview",
    }
}

fn row(w: &mut World, parent: Entity, gap: f32) -> Entity {
    let r = panel(
        w,
        parent,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap,
            ..Layout::row()
        },
    );
    w.insert(
        r,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    r
}

fn command(
    w: &mut World,
    parent: Entity,
    s: &mut State,
    title: &str,
    action: Action,
    variant: ButtonVariant,
) -> Entity {
    let enabled = s.chatgpt.pending.is_none();
    account_button(w, parent, s, title, action, variant, enabled)
}

fn account_button(
    w: &mut World,
    parent: Entity,
    s: &mut State,
    title: &str,
    action: Action,
    variant: ButtonVariant,
    enabled: bool,
) -> Entity {
    push(w, parent, s, variant, title, title.into(), action, enabled)
}

fn card_content(
    w: &mut World,
    s: &mut State,
    body: Entity,
    header: Header<'_>,
    expanded: bool,
    toggle: Action,
) -> Option<Entity> {
    let card_root = panel(
        w,
        body,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::column()
        },
    );
    visual::plane(w, card_root, Token::Raised);
    card(w, card_root);
    let h = button(w, card_root, s, header.title, toggle, true);
    w.remove::<visual::FitLabel>(h.root);
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(70.),
        ..Layout::column()
    };
    fill_layers(w, h.root);
    w.insert(h.label, Hidden);
    let bar = row(w, h.root, 12.);
    w.insert(
        bar,
        Absolute {
            left: Some(14.),
            right: Some(14.),
            top: Some(0.),
            bottom: Some(0.),
        },
    );
    let logo = w.spawn((
        Layout {
            width: Size::Px(42.),
            height: Size::Px(42.),
            ..Layout::column()
        },
        Radius(11.),
        Color::rgb(0.08, 0.09, 0.10),
    ));
    set_parent(w, logo, bar);
    if let Some((id, svg)) = header.logo {
        if !w.has_resource::<LogosLoaded>() {
            w.insert_resource(LogosLoaded::default());
        }
        if w.resource_mut::<LogosLoaded>().unwrap().0.insert(id) {
            let image = rndr_render::decode_svg(svg, 128, 128).expect("bundled account logo");
            rndr_render::load_rgba(w, id, image.width, image.height, image.rgba).unwrap();
        }
        if id == GITHUB_LOGO {
            w.get_mut::<Layout>(logo).unwrap().padding = 8.;
        }
        let image = w.spawn((
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                ..Layout::column()
            },
            ImageView::new(id),
        ));
        set_parent(w, image, logo);
    } else {
        w.insert(logo, Align::center());
        text(
            w,
            logo,
            &Icon::GitBranch.scalar().to_string(),
            Typography::Heading,
        )
        .unwrap();
    }
    let names = panel(
        w,
        bar,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 2.,
            ..Layout::column()
        },
    );
    label(w, names, header.title, Typography::Emphasis);
    let sub = quiet(w, names, header.detail);
    w.get_mut::<Label>(sub).unwrap().overflow = TextOverflow::Ellipsis;
    let state = header.state;
    if !state.is_empty() {
        if header.connected {
            let dot = panel(
                w,
                bar,
                Layout {
                    width: Size::Px(7.),
                    height: Size::Px(7.),
                    ..Layout::row()
                },
            );
            w.insert(dot, Radius(4.));
            visual::plane(w, dot, Token::HueGreen);
        }
        let status_label = text(w, bar, state, Typography::Secondary).unwrap();
        w.get_mut::<Layout>(status_label).unwrap().width = Size::Hug;
    }
    let arrow = if expanded {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let chevron = text(w, bar, &arrow.scalar().to_string(), Typography::Secondary).unwrap();
    w.get_mut::<Layout>(chevron).unwrap().width = Size::Hug;
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        sem.description = format!(
            "{}. {}. {state}",
            if expanded { "Expanded" } else { "Collapsed" },
            header.detail
        );
    }
    if !expanded {
        return None;
    }
    visual::rule(w, card_root);
    Some(panel(
        w,
        card_root,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            padding: 14.,
            gap: 10.,
            ..Layout::column()
        },
    ))
}

fn saved(w: &mut World, s: &mut State, p: Entity, status: &Status) {
    for profile in &status.profiles {
        let r = row(w, p, 10.);
        let name = profile
            .email
            .as_deref()
            .or(profile.account_id.as_deref())
            .unwrap_or("Account");
        let col = panel(
            w,
            r,
            Layout {
                width: Size::Fill,
                height: Size::Hug,
                gap: 2.,
                ..Layout::column()
            },
        );
        label(w, col, name, Typography::Emphasis);
        let duplicate = status.profiles.iter().any(|other| {
            other.client_id != profile.client_id
                && other.email.as_deref().or(other.account_id.as_deref())
                    == profile.email.as_deref().or(profile.account_id.as_deref())
                && other.auth_method == profile.auth_method
        });
        let method = method_name(profile.auth_method);
        let desc = if duplicate {
            let id = &profile.client_id;
            format!(
                "{method}  ·  {}",
                id.get(id.len().saturating_sub(8)..).unwrap_or(id)
            )
        } else {
            method.to_string()
        };
        quiet(w, col, &desc);
        if status.client_id.as_ref() == Some(&profile.client_id) {
            let active = text(w, r, "Selected", Typography::Secondary).unwrap();
            w.get_mut::<Layout>(active).unwrap().width = Size::Hug;
        } else {
            command(
                w,
                r,
                s,
                "Use account",
                Action::ChatGptSelect(profile.client_id.clone()),
                ButtonVariant::Secondary,
            );
        }
    }
    if status.connected {
        command(
            w,
            p,
            s,
            "Sign out of ChatGPT",
            Action::ChatGptDisconnect,
            ButtonVariant::Quiet,
        );
    }
}

fn login(w: &mut World, s: &mut State, p: Entity, status: &Status, adding: bool) {
    label(w, p, "Sign-in method", Typography::Emphasis);
    let methods = row(w, p, 6.);
    w.insert(methods, Wrap { line_gap: 4. });
    for (value, title, spoken) in [
        (
            Method::CodexLegacy,
            "Codex legacy (recommended)",
            "Codex (legacy, recommended)",
        ),
        (
            Method::Registered,
            "ChatGPT preview",
            "Sign in with ChatGPT (preview)",
        ),
    ] {
        let chosen = value == s.chatgpt.method;
        let root = command(
            w,
            methods,
            s,
            title,
            Action::ChatGptMethod(value),
            if chosen {
                ButtonVariant::Secondary
            } else {
                ButtonVariant::Quiet
            },
        );
        if chosen {
            mark(w, root);
        }
        if let Some(sem) = w.get_mut::<Semantics>(root) {
            sem.name = Some(spoken.into());
            sem.description = if chosen { "Selected" } else { "" }.into();
        }
    }
    let title = if !adding && s.chatgpt.consent_needed() {
        "Enable ChatGPT plan usage"
    } else if !adding
        && status.status == "reauth_required"
        && status.auth_method == Some(s.chatgpt.method)
    {
        "Reconnect ChatGPT"
    } else {
        "Continue with ChatGPT"
    };
    command(
        w,
        p,
        s,
        title,
        Action::ChatGptLogin { add: adding },
        ButtonVariant::Primary,
    );
}

pub(super) fn chatgpt_account(w: &mut World, s: &mut State, body: Entity) {
    let status = s.chatgpt.status.clone();
    let status = status.as_ref();
    let email = status.and_then(|s| s.email.as_deref().or(s.account_id.as_deref()));
    let method = status.and_then(|s| s.auth_method).map(method_name);
    let detail = match (email, method) {
        (Some(email), Some(method)) => format!("{email}  ·  {method}"),
        (Some(email), None) => email.to_string(),
        (None, Some(method)) => method.to_string(),
        _ => "Subscription models".into(),
    };
    let state = match status.map(|s| s.status.as_str()) {
        Some("connected" | "refresh_required") => "Connected",
        Some("plan_usage_disabled") => "Consent needed",
        Some("reauth_required") => "Reconnect",
        Some("signed_out") => "Signed out",
        _ => "",
    };

    let h = Header {
        title: "ChatGPT account",
        detail: &detail,
        state,
        connected: status.is_some_and(chatgpt::ready),
        logo: Some((
            CHATGPT_LOGO,
            include_bytes!(
                "../../medousa-home/static/brand/external-agents/openai-blossom-white.svg"
            ),
        )),
    };
    let Some(content) = card_content(
        w,
        s,
        body,
        h,
        s.open.contains("chatgpt"),
        Action::Toggle("chatgpt"),
    ) else {
        return;
    };
    if s.chatgpt.cancel.is_some() {
        quiet(
            w,
            content,
            "Finish signing in in your browser, then return to Medousa.",
        );
        button(w, content, s, "Cancel sign-in", Action::ChatGptCancel, true);
    } else if let Some(status) = status {
        let has_account = !status.profiles.is_empty() || status.connected;
        if !has_account {
            login(w, s, content, status, false);
        }
        let controls = row(w, content, 6.);

        let manage = s.open.contains("chatgpt.accounts");
        let adding = s.open.contains("chatgpt.add");
        if has_account {
            let title = if status.profiles.len() > 1 {
                format!("Accounts ({})", status.profiles.len())
            } else {
                "Manage account".into()
            };
            let accounts = command(
                w,
                controls,
                s,
                &title,
                Action::Toggle("chatgpt.accounts"),
                ButtonVariant::Secondary,
            );
            if manage {
                mark(w, accounts);
            }
            let add = command(
                w,
                controls,
                s,
                "Add account",
                Action::Toggle("chatgpt.add"),
                ButtonVariant::Quiet,
            );
            if adding {
                mark(w, add);
            }
            panel(
                w,
                controls,
                Layout {
                    width: Size::Fill,
                    height: Size::Px(1.),
                    ..Layout::row()
                },
            );
        }
        command(
            w,
            controls,
            s,
            "Manage usage",
            Action::OpenGuide("https://chatgpt.com/settings/usage"),
            ButtonVariant::Quiet,
        );
        let id = next();
        visual::icon_action(
            w,
            controls,
            id,
            Icon::RefreshCw,
            "Refresh status",
            s.chatgpt.pending.is_none(),
        );
        s.actions.insert(id, Action::ChatGptRefresh);
        if manage {
            visual::rule(w, content);
            saved(w, s, content, status);
        }
        if has_account && (adding || (!chatgpt::ready(status) && !manage)) {
            login(w, s, content, status, adding);
        }
    } else if s.chatgpt.pending.is_some() {
        quiet(w, content, "Checking account…");
    } else {
        command(
            w,
            content,
            s,
            "Refresh status",
            Action::ChatGptRefresh,
            ButtonVariant::Secondary,
        );
    }
    if !s.chatgpt.note.is_empty() {
        quiet(w, content, &s.chatgpt.note);
    }
}

pub(super) fn review_account(
    w: &mut World,
    s: &mut State,
    body: Entity,
    provider: &medousa_types::ReviewProviderDescriptor,
    connections: &[medousa_types::IntegrationConnection],
) {
    let linked = connections
        .iter()
        .filter(|c| c.kind == provider.id)
        .collect::<Vec<_>>();
    let host = provider
        .hosts
        .first()
        .map(String::as_str)
        .unwrap_or_default();
    let connected = linked
        .iter()
        .any(|c| c.secrets.oauth_bundle || c.secrets.api_key);
    let flow = s.sign_in.clone().filter(|f| f.provider == provider.id);
    let starting = flow.is_none()
        && s.account_busy
            .as_ref()
            .is_some_and(|(_, who)| who == &provider.id);
    let detail = match linked.as_slice() {
        [account] => {
            let name = account.label.as_deref().unwrap_or(&provider.label);
            let site = account
                .base_url
                .as_deref()
                .unwrap_or(host)
                .trim_start_matches("https://");
            if site.is_empty() {
                name.into()
            } else {
                format!("{name}  ·  {site}")
            }
        }
        [] => "Pull requests and code reviews".into(),
        accounts => format!("{} saved accounts", accounts.len()),
    };
    let state = match &flow {
        Some(f) if f.paused => "Check paused",
        Some(_) => "Awaiting approval",
        None if starting => "Starting sign-in",
        None if connected => "Connected",
        None => "Signed out",
    };
    let h = Header {
        title: &provider.label,
        detail: &detail,
        state,
        connected: connected && flow.is_none() && !starting,
        logo: (provider.id == "github")
            .then_some((GITHUB_LOGO, include_bytes!("../assets/github-mark.svg"))),
    };
    let expanded = s.review_account_open.as_ref() == Some(&provider.id);
    let Some(content) = card_content(
        w,
        s,
        body,
        h,
        expanded,
        Action::ReviewAccount(provider.id.clone()),
    ) else {
        return;
    };
    if let Some(flow) = flow {
        label(
            w,
            content,
            &format!("Enter this code on {}", provider.label),
            Typography::Emphasis,
        );
        let code_row = row(w, content, 10.);
        let tile = panel(
            w,
            code_row,
            Layout {
                width: Size::Hug,
                height: Size::Hug,
                padding: 10.,
                ..Layout::column()
            },
        );
        visual::plane(w, tile, Token::CodeFill);
        w.insert(tile, Radius(8.));
        let code = text(w, tile, &flow.code, Typography::Code).unwrap();
        w.get_mut::<Layout>(code).unwrap().width = Size::Hug;
        w.insert(
            code,
            TextStyle {
                family: "monospace".into(),
                size: 22.,
                letter_spacing: 2.5,
                ..Default::default()
            },
        );
        account_button(
            w,
            code_row,
            s,
            if flow.copied { "Copied" } else { "Copy code" },
            Action::CopyCode,
            ButtonVariant::Secondary,
            true,
        );
        let controls = row(w, content, 6.);
        w.insert(controls, Wrap { line_gap: 4. });
        account_button(
            w,
            controls,
            s,
            "Open sign-in page",
            Action::OpenSignIn,
            ButtonVariant::Primary,
            true,
        );
        if flow.paused {
            account_button(
                w,
                controls,
                s,
                "Retry connection",
                Action::RetrySignIn,
                ButtonVariant::Secondary,
                true,
            );
        }
        account_button(
            w,
            controls,
            s,
            "Cancel",
            Action::CancelSignIn,
            ButtonVariant::Quiet,
            true,
        );
        return;
    }
    let controls = row(w, content, 6.);
    let idle = s.account_busy.is_none() && s.sign_in.is_none();
    let title = if starting {
        "Opening browser…".into()
    } else if connected {
        "Add account".into()
    } else {
        format!("Sign in with {}", provider.label)
    };
    let root = account_button(
        w,
        controls,
        s,
        &title,
        Action::SignIn(provider.id.clone(), host.into()),
        if connected {
            ButtonVariant::Secondary
        } else {
            ButtonVariant::Primary
        },
        idle,
    );
    if connected && let Some(sem) = w.get_mut::<Semantics>(root) {
        sem.name = Some(format!("Add {} account", provider.label));
    }
    for account in &linked {
        let line = if linked.len() > 1 {
            let line = row(w, content, 10.);
            let col = panel(
                w,
                line,
                Layout {
                    width: Size::Fill,
                    height: Size::Hug,
                    gap: 2.,
                    ..Layout::column()
                },
            );
            label(
                w,
                col,
                account.label.as_deref().unwrap_or(&provider.label),
                Typography::Emphasis,
            );
            if let Some(url) = &account.base_url {
                quiet(w, col, url.trim_start_matches("https://"));
            }
            line
        } else {
            panel(
                w,
                controls,
                Layout {
                    width: Size::Fill,
                    height: Size::Px(1.),
                    ..Layout::row()
                },
            );
            controls
        };
        let root = account_button(
            w,
            line,
            s,
            "Disconnect",
            Action::Disconnect(account.connection_id.to_string()),
            ButtonVariant::Quiet,
            idle,
        );
        if let Some(sem) = w.get_mut::<Semantics>(root) {
            sem.name = Some(format!(
                "Disconnect {}",
                account.label.as_deref().unwrap_or(&provider.label)
            ));
        }
    }
}

/// GitHub before its review package is here: the card stays, and setting it
/// up installs the package so signing in can follow in the same card.
pub(super) fn review_setup(w: &mut World, s: &mut State, body: Entity) {
    const PACKAGE: &str = "review-github";
    let installing = s.busy.as_ref().is_some_and(|(_, id)| id == PACKAGE);
    let h = Header {
        title: "GitHub",
        detail: "Pull requests and code reviews",
        state: if installing {
            "Installing…"
        } else {
            "Not set up"
        },
        connected: false,
        logo: Some((GITHUB_LOGO, include_bytes!("../assets/github-mark.svg"))),
    };
    let expanded = s.review_account_open.as_deref() == Some("github");
    let Some(content) = card_content(
        w,
        s,
        body,
        h,
        expanded,
        Action::ReviewAccount("github".into()),
    ) else {
        return;
    };
    if !s.local() {
        // Packages live beside the daemon; this window can't install there.
        quiet(
            w,
            content,
            "Install GitHub reviews on the workshop's machine with `medousa pull review-github`, then sign in here.",
        );
        return;
    }
    quiet(
        w,
        content,
        "Sign-in needs the GitHub reviews package. Setting up installs it, then you sign in with a code.",
    );
    let controls = row(w, content, 6.);
    account_button(
        w,
        controls,
        s,
        if installing {
            "Installing…"
        } else {
            "Set up GitHub"
        },
        Action::Install(PACKAGE.into()),
        ButtonVariant::Primary,
        s.busy.is_none(),
    );
}
