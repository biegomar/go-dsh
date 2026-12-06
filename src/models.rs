//! The model catalog of the DSH web UI and the resolution of `-m` / `--effort`.
//!
//! The catalog lists every provider the user enabled (DeepSeek, OpenAI, Anthropic, ...) with its
//! models and the reasoning efforts each model accepts. It comes from `session/modelCatalog` and
//! is therefore only available while the web UI runs. Without it, `resolve` falls back to a
//! syntactic check and trusts the user's provider and model names.

use serde_json::{json, Value};

use crate::util::{DshgoError, Result};
use crate::web;

/// Every effort id any provider uses; the offline check cannot know more.
pub const KNOWN_EFFORTS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

const FALLBACK_PROVIDER: &str = "deepseek-official";
const FALLBACK_MODEL: &str = "deepseek-flash";

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub id: String,
    pub name: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    /// `{provider, model, reasoningEffort?}` the UI uses for unconfigured sessions.
    pub default: Value,
    pub routable: Vec<String>,
    pub providers: Vec<Provider>,
    pub failures: Vec<Failure>,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

impl Catalog {
    pub fn from_value(v: &Value) -> Catalog {
        let list = |x: &Value| x.as_array().cloned().unwrap_or_default();
        let providers = list(&v["groups"])
            .iter()
            .map(|g| Provider {
                id: text(g, "id"),
                name: text(g, "name"),
                models: list(&g["models"])
                    .iter()
                    .map(|m| Model {
                        id: text(m, "id"),
                        name: text(m, "name"),
                        efforts: list(&m["reasoning"]["efforts"])
                            .iter()
                            .filter_map(|e| e.get("id").and_then(Value::as_str).or_else(|| e.as_str()).map(String::from))
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        Catalog {
            default: v.get("default").cloned().unwrap_or(Value::Null),
            routable: list(&v["routableProviders"]).iter().filter_map(|p| p.as_str().map(String::from)).collect(),
            providers,
            failures: list(&v["failures"]).iter().map(|f| Failure { id: text(f, "id"), name: text(f, "name"), message: text(f, "message") }).collect(),
        }
    }

    /// Ask the running web UI for its catalog.
    pub fn fetch() -> Result<Catalog> {
        Ok(Catalog::from_value(&web::call("session/modelCatalog", json!({}))?))
    }

    fn default_str(&self, key: &str) -> Option<String> {
        self.default.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from)
    }

    fn model(&self, provider: &str, model: &str) -> Option<&Model> {
        self.providers.iter().find(|p| p.id == provider)?.models.iter().find(|m| m.id == model)
    }
}

/// Convenience names for the two DeepSeek models.
fn alias(model: &str) -> &str {
    match model {
        "flash" => "deepseek-flash",
        "pro" | "v4-pro" => "deepseek-v4-pro",
        other => other,
    }
}

fn unknown_model(model: &str) -> DshgoError {
    DshgoError::new(format!("Unknown model \"{model}\""), 2).hint("go-dsh models lists every provider and model; use provider/model to pick a provider")
}

/// Choose provider and model for `spec` (`model` or `provider/model`).
fn pick(catalog: Option<&Catalog>, spec: &str, preferred: Option<String>) -> Result<(String, String)> {
    let Some(cat) = catalog else {
        return Ok(match spec.split_once('/') {
            Some((p, m)) if !p.is_empty() && !m.is_empty() => (p.to_string(), alias(m).to_string()),
            _ => (preferred.unwrap_or_else(|| FALLBACK_PROVIDER.into()), alias(spec).to_string()),
        });
    };
    if let Some((p, m)) = spec.split_once('/') {
        if let Some(provider) = cat.providers.iter().find(|x| x.id == p) {
            let m = alias(m);
            if provider.models.iter().any(|x| x.id == m) {
                return Ok((p.to_string(), m.to_string()));
            }
            let ids: Vec<&str> = provider.models.iter().map(|x| x.id.as_str()).collect();
            return Err(DshgoError::new(format!("Provider \"{p}\" has no model \"{m}\""), 2).hint(format!("available: {}", ids.join(", "))));
        }
    }
    let m = alias(spec);
    let owners: Vec<&Provider> = cat.providers.iter().filter(|p| p.models.iter().any(|x| x.id == m)).collect();
    match owners.as_slice() {
        [] => Err(unknown_model(spec)),
        [only] => Ok((only.id.clone(), m.to_string())),
        many => match preferred.and_then(|p| many.iter().find(|o| o.id == p)) {
            Some(o) => Ok((o.id.clone(), m.to_string())),
            None => {
                let ids: Vec<String> = many.iter().map(|o| format!("{}/{m}", o.id)).collect();
                Err(DshgoError::new(format!("Model \"{m}\" exists at several providers"), 2).hint(format!("pick one: {}", ids.join(", "))))
            }
        },
    }
}

fn check_effort(effort: &str, allowed: Option<&Model>, model: &str) -> Result<()> {
    match allowed {
        Some(m) if m.efforts.is_empty() => Err(DshgoError::new(format!("Model \"{model}\" has no selectable effort"), 2)),
        Some(m) if !m.efforts.iter().any(|e| e == effort) => {
            Err(DshgoError::new(format!("--effort \"{effort}\" is not offered by {model}"), 2).hint(format!("allowed: {}", m.efforts.join(", "))))
        }
        Some(_) => Ok(()),
        None if KNOWN_EFFORTS.contains(&effort) => Ok(()),
        None => Err(DshgoError::new(format!("--effort must be one of {}", KNOWN_EFFORTS.join(", ")), 2)),
    }
}

/// The `agent-default-model` block for a job. `current` is the user's configured block (or Null);
/// `model` / `effort` are the overrides from the command line.
pub fn resolve(catalog: Option<&Catalog>, current: &Value, model: Option<&str>, effort: Option<&str>) -> Result<Value> {
    let cur = |k: &str| current.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
    let cur_provider = cur("provider").or_else(|| catalog.and_then(|c| c.default_str("provider")));
    let (provider, model_id) = match model.filter(|m| !m.is_empty()) {
        Some(spec) => pick(catalog, spec, cur_provider.clone())?,
        None => (
            cur_provider.clone().unwrap_or_else(|| FALLBACK_PROVIDER.into()),
            cur("model").or_else(|| catalog.and_then(|c| c.default_str("model"))).unwrap_or_else(|| FALLBACK_MODEL.into()),
        ),
    };
    let known = catalog.and_then(|c| c.model(&provider, &model_id));
    let reasoning = match effort {
        Some(e) => {
            check_effort(e, known, &model_id)?;
            Some(e.to_string())
        }
        None => cur("reasoningEffort").filter(|e| match known {
            Some(m) => m.efforts.iter().any(|x| x == e),
            None => cur_provider.as_deref() == Some(provider.as_str()),
        }),
    };
    let mut sel = json!({ "provider": provider, "model": model_id });
    if let Some(r) = reasoning {
        sel["reasoningEffort"] = Value::String(r);
    }
    Ok(sel)
}

/// Early check of `-m` / `--effort` before a job is created. Uses the catalog when the web UI
/// answers, otherwise only checks the effort name.
pub fn check_opts(model: Option<&str>, effort: Option<&str>) -> Result<()> {
    if model.is_none() && effort.is_none() {
        return Ok(());
    }
    let catalog = Catalog::fetch().ok();
    resolve(catalog.as_ref(), &Value::Null, model, effort).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Catalog {
        Catalog::from_value(&json!({
            "default": { "provider": "deepseek-official", "model": "deepseek-v4-pro", "reasoningEffort": "high" },
            "routableProviders": ["deepseek-official", "deepseek-account", "anthropic"],
            "groups": [
                { "id": "deepseek-official", "name": "DeepSeek API", "models": [
                    { "id": "deepseek-flash", "name": "Flash", "reasoning": { "efforts": [{"id":"off","name":"Off"},{"id":"high","name":"High"},{"id":"max","name":"Max"}] } },
                    { "id": "deepseek-v4-pro", "name": "Pro", "reasoning": { "efforts": [{"id":"off","name":"Off"},{"id":"high","name":"High"},{"id":"max","name":"Max"}] } } ] },
                { "id": "deepseek-account", "name": "DeepSeek Account", "models": [
                    { "id": "deepseek-flash", "name": "Flash", "reasoning": { "efforts": [{"id":"off","name":"Off"},{"id":"high","name":"High"}] } } ] },
                { "id": "anthropic", "name": "anthropic", "models": [
                    { "id": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5", "reasoning": { "efforts": [{"id":"low","name":"Low"},{"id":"medium","name":"Medium"},{"id":"xhigh","name":"X"}] } },
                    { "id": "claude-plain", "name": "No effort" } ] }
            ],
            "failures": [{ "id": "openai", "name": "openai", "message": "no key" }]
        }))
    }

    fn current() -> Value {
        json!({ "provider": "deepseek-official", "model": "deepseek-v4-pro", "reasoningEffort": "high" })
    }

    #[test]
    fn parses_catalog() {
        let c = sample();
        assert_eq!(c.providers.len(), 3);
        assert_eq!(c.providers[2].models[0].efforts, vec!["low", "medium", "xhigh"]);
        assert!(c.providers[2].models[1].efforts.is_empty());
        assert_eq!(c.failures[0].message, "no key");
        assert_eq!(c.routable.len(), 3);
    }

    #[test]
    fn unique_model_finds_its_provider() {
        let sel = resolve(Some(&sample()), &current(), Some("claude-sonnet-5-5"), Some("xhigh")).unwrap();
        assert_eq!(sel, json!({ "provider": "anthropic", "model": "claude-sonnet-5-5", "reasoningEffort": "xhigh" }));
    }

    #[test]
    fn provider_prefix_selects_the_provider() {
        let sel = resolve(Some(&sample()), &current(), Some("deepseek-account/flash"), None).unwrap();
        assert_eq!(sel["provider"], "deepseek-account");
        assert_eq!(sel["model"], "deepseek-flash");
    }

    #[test]
    fn ambiguous_model_prefers_the_current_provider() {
        let sel = resolve(Some(&sample()), &current(), Some("flash"), None).unwrap();
        assert_eq!(sel["provider"], "deepseek-official");
        let other = json!({ "provider": "anthropic", "model": "claude-plain" });
        let err = resolve(Some(&sample()), &other, Some("flash"), None).unwrap_err();
        assert_eq!(err.code, 2);
        assert!(err.hint.unwrap().contains("deepseek-official/deepseek-flash"));
    }

    #[test]
    fn unknown_model_and_provider_model_are_errors() {
        assert!(resolve(Some(&sample()), &current(), Some("gpt-x"), None).is_err());
        let err = resolve(Some(&sample()), &current(), Some("anthropic/nope"), None).unwrap_err();
        assert!(err.hint.unwrap().contains("claude-sonnet-5-5"));
    }

    #[test]
    fn effort_is_checked_per_model() {
        let err = resolve(Some(&sample()), &current(), Some("claude-sonnet-5-5"), Some("max")).unwrap_err();
        assert!(err.hint.unwrap().contains("low, medium, xhigh"));
        assert!(resolve(Some(&sample()), &current(), Some("claude-plain"), Some("low")).is_err());
        assert!(resolve(Some(&sample()), &current(), None, Some("max")).is_ok());
    }

    #[test]
    fn current_effort_is_dropped_when_the_new_model_does_not_offer_it() {
        let sel = resolve(Some(&sample()), &current(), Some("claude-sonnet-5-5"), None).unwrap();
        assert!(sel.get("reasoningEffort").is_none());
        let kept = resolve(Some(&sample()), &current(), Some("flash"), None).unwrap();
        assert_eq!(kept["reasoningEffort"], "high");
    }

    #[test]
    fn offline_trusts_names_and_checks_effort_words() {
        let sel = resolve(None, &current(), Some("anthropic/claude-sonnet-5-5"), Some("medium")).unwrap();
        assert_eq!(sel, json!({ "provider": "anthropic", "model": "claude-sonnet-5-5", "reasoningEffort": "medium" }));
        let same = resolve(None, &current(), Some("pro"), None).unwrap();
        assert_eq!(same, json!({ "provider": "deepseek-official", "model": "deepseek-v4-pro", "reasoningEffort": "high" }));
        assert_eq!(resolve(None, &Value::Null, None, Some("bogus")).unwrap_err().code, 2);
        assert_eq!(resolve(None, &Value::Null, None, None).unwrap()["model"], "deepseek-flash");
    }
}
