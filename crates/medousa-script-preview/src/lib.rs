//! Static preview and a separate, isolated event evaluator. Neither publishes effects.
pub mod event;
use grapheme_artifact::{MirFunctionKind, MirInst};
use grapheme_runtime::{EffectKind, ModuleAbi, ModuleManifest};
use grapheme_sdk::{Diagnostic, GraphemeEngine};
use medousa_forge::{
    automation::{Envelope, Fact, Predicate},
    model::{OperationId, WorkId},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub id: String,
    pub version: u32,
    pub body_hash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub workshop: String,
    pub work_id: WorkId,
    pub subscriber: String,
    pub expected_revision: u64,
    pub after_seq: u64,
    pub predicate: Predicate,
    pub script: Script,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DryRun {
    pub proposal: Proposal,
    pub binding: String,
    pub event: Envelope,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Validated { plan: Plan },
    Preview { plan: Plan, event_id: String },
    Denied { reason: Denial },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Denial {
    Unavailable,
    InvalidProposal,
    ScriptDrift,
    Limit,
    InvalidSource(Vec<Diagnostic>),
    MissingModule,
    MissingOperation,
    NotAllowed,
    Unsupported,
    BindingDrift,
    InvalidEvent,
    NoMatch,
}
use Denial::*;

#[derive(Debug, Serialize)]
pub struct Plan {
    pub binding: String,
    pub revision: u64,
    pub artifact_id: String,
    pub manifest_digest: String,
    pub operations: Vec<String>,
}

/// Inputs owned by the daemon, never deserialized from a preview request.
pub struct Snapshot {
    pub authority: String,
    pub saved: Script,
    pub declared_modules: Vec<String>,
    pub source: String,
    pub catalog: Vec<ModuleManifest>,
    pub allowed: Vec<String>,
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
fn fingerprint(value: impl Serialize) -> Result<String, Denial> {
    Ok(digest(
        &serde_json::to_vec(&value).map_err(|_| Unavailable)?,
    ))
}

impl Snapshot {
    fn module(&self, name: &str) -> Result<&ModuleManifest, Denial> {
        let mut entries = self
            .catalog
            .iter()
            .filter(|m| m.module_id.eq_ignore_ascii_case(name));
        let entry = entries.next().ok_or(MissingModule)?;
        if entries.next().is_some() {
            return Err(Unsupported);
        }
        if !self.allowed.is_empty() && !self.allowed.iter().any(|a| a.eq_ignore_ascii_case(name)) {
            return Err(NotAllowed);
        }
        Ok(entry)
    }

    pub fn validate(&self, p: &Proposal) -> Result<Plan, Denial> {
        for id in [&p.workshop, p.work_id.as_str(), &p.subscriber] {
            WorkId::parse_storage(id).map_err(|_| InvalidProposal)?;
        }
        if p.expected_revision >= medousa_forge::automation::MAX_REVISIONS as u64
            || p.workshop != self.authority
            || p.after_seq == 0
            || p.after_seq == u64::MAX
            || p.script.version == 0
            || p.script.id.is_empty()
            || p.script.id.len() > 128
        {
            return Err(InvalidProposal);
        }
        let revision = p.expected_revision.checked_add(1).ok_or(InvalidProposal)?;
        self.check(&p.script, p, revision, false)
    }

    fn check(
        &self,
        script: &Script,
        scope: impl Serialize,
        revision: u64,
        live: bool,
    ) -> Result<Plan, Denial> {
        if self.source.len() > 4096 || self.declared_modules.len() > 32 {
            return Err(Limit);
        }
        if script != &self.saved || digest(self.source.as_bytes()) != script.body_hash {
            return Err(ScriptDrift);
        }
        // Conservative before entering the recursive parser, including delimiters in literals.
        if self
            .source
            .bytes()
            .filter(|b| matches!(b, b'{' | b'[' | b'('))
            .count()
            > 32
        {
            return Err(Limit);
        }
        // Limit operator chains too: the compiler recursively lowers expressions.
        if self
            .source
            .bytes()
            .filter(|b| b"+-*/%!=<>|&^".contains(b))
            .count()
            > 64
        {
            return Err(Limit);
        }
        if self.source.contains("sgrant-") {
            return Err(NotAllowed);
        }
        let engine = GraphemeEngine::builder().build();
        let mut errors = engine.diagnostics(&self.source);
        if !errors.is_empty() {
            errors.truncate(4);
            for e in &mut errors {
                e.message = e.message.chars().take(256).collect();
            }
            return Err(InvalidSource(errors));
        }
        let artifact = engine
            .compile_artifact(&self.source)
            .map_err(|_| Unsupported)?;
        for module in &self.declared_modules {
            self.module(module)?;
        }
        // Unused imports are erased by MIR. Do not silently accept unresolved paths or aliases.
        let ast = grapheme_compiler::parse(&self.source).map_err(|_| Unsupported)?;
        let [grapheme_compiler::ast::Definition::Query(query)] = ast.definitions.as_slice() else {
            return Err(Unsupported);
        };
        if !query.directives.is_empty()
            || !query.statements.is_empty()
            || !query.variables.is_empty()
            || !query.throws.is_empty()
        {
            return Err(Unsupported);
        }
        for import in ast.imports {
            let id = import.path.strip_prefix("grapheme/").ok_or(Unsupported)?;
            self.module(id)?;
            if import.alias != id
                || !matches!(import.kind, grapheme_compiler::ast::ImportKind::Module)
            {
                return Err(Unsupported);
            }
        }
        let mir = &artifact.payload.mir;
        let [function] = mir.functions.as_slice() else {
            return Err(Unsupported);
        };
        let [block] = function.blocks.as_slice() else {
            return Err(Unsupported);
        };
        if !mir.stores.is_empty()
            || !mir.views.is_empty()
            || !mir.ui_glyphs.is_empty()
            || function.loop_config.is_some()
            || function.retry_config.is_some()
            || function.timeout_config.is_some()
            || function.intent_config.is_some()
            || function.store.is_some()
            || !function.params.is_empty()
            || !matches!(function.kind, MirFunctionKind::Query)
        {
            return Err(Unsupported);
        }
        if !(1..=16).contains(&block.instructions.len()) {
            return Err(Limit);
        }
        let mut operations = Vec::new();
        for inst in &block.instructions {
            let MirInst::Call {
                module: Some(name),
                op,
                ..
            } = inst
            else {
                return Err(Unsupported);
            };
            let module = self.module(name)?;
            let mut exports = module.exported_ops.iter().filter(|o| o.op == *op);
            let export = exports.next().ok_or(MissingOperation)?;
            // Even apparently pure host calls are outside this static preview profile.
            if exports.next().is_some()
                || (!live && name != "core")
                || (live
                    && !matches!(
                        (name.as_str(), op.as_str()),
                        ("core", "echo") | ("automation", "follow_up" | "notify")
                    ))
                || module.module_id != *name
                || module.abi != ModuleAbi::MirV1
                || (!matches!(export.effect, EffectKind::Pure) && !(live && name == "automation"))
            {
                return Err(NotAllowed);
            }
            operations.push(format!("{name}.{op}"));
        }
        if artifact
            .required_capabilities
            .iter()
            .any(|cap| !operations.contains(cap))
        {
            return Err(NotAllowed);
        }
        // Bind the full ordered host overlay, including ABI, exports, effects and limits.
        let manifest_digest = fingerprint((
            &self.catalog,
            &self.allowed,
            &self.declared_modules,
            &artifact.required_capabilities,
        ))?;
        let binding = fingerprint((
            if live {
                "medousa.event.v1"
            } else {
                "medousa.static-core.v1"
            },
            scope,
            revision,
            &manifest_digest,
            &artifact.artifact_id,
        ))?;
        Ok(Plan {
            binding,
            revision,
            manifest_digest,
            artifact_id: artifact.artifact_id,
            operations,
        })
    }

    pub fn dry_run(&self, request: &DryRun) -> Result<Outcome, Denial> {
        let p = &request.proposal;
        let plan = self.validate(p)?;
        if plan.binding != request.binding {
            return Err(BindingDrift);
        }
        let e = &request.event;
        if e.version != 1
            || e.workshop != p.workshop
            || e.work_id != p.work_id
            || OperationId::parse_storage(e.causation.as_str()).is_err()
        {
            return Err(InvalidEvent);
        }
        let kind = match &e.fact {
            Fact::Accepted { .. } => "accepted",
            Fact::Merged { old_oid, new_oid } => {
                let (a, b) = (old_oid.as_str(), new_oid.as_str());
                if a.len() != b.len()
                    || a.eq_ignore_ascii_case(b)
                    || [a, b].iter().any(|s| {
                        !matches!(s.len(), 40 | 64)
                            || !s.bytes().all(|c| c.is_ascii_hexdigit())
                            || s.bytes().all(|c| c == b'0')
                    })
                {
                    return Err(InvalidEvent);
                }
                "merged"
            }
        };
        let seq =
            e.id.split(':')
                .nth(1)
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or(InvalidEvent)?;
        if e.id != format!("{}:{seq}:{kind}", p.work_id) {
            return Err(InvalidEvent);
        }
        if seq <= p.after_seq || !p.predicate.matches(&e.fact) {
            return Err(NoMatch);
        }
        Ok(Outcome::Preview {
            plan,
            event_id: e.id.clone(),
        })
    }
}

#[cfg(test)]
mod tests;
