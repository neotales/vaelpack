//! Go `text/template` + Sprig rendering engine backed by `neotales-gotmpl` and `neotales-sprig`.

use crate::Error;
use neotales_gotmpl::{FuncMap, MissingValueBehavior, RenderOptions, Template, Value as TmValue};
use neotales_sprig::{Value as SpValue, hermetic_names};
use std::collections::BTreeMap;

/// Standard `GoReleaser`-compatible variables exposed to Go templates.
#[derive(Debug, Clone, Default)]
pub struct TemplateContext {
    /// Project name (`.ProjectName`).
    pub project_name: String,
    /// Release version without leading `v` (`.Version`).
    pub version: String,
    /// Git tag (`.Tag`).
    pub tag: String,
    /// Previous git tag (`.PreviousTag`).
    pub previous_tag: String,
    /// Full commit hash (`.FullCommit`, `.Commit`).
    pub commit: String,
    /// Short commit hash (`.ShortCommit`).
    pub short_commit: String,
    /// Branch name (`.Branch`).
    pub branch: String,
    /// Target OS (`.Os`).
    pub os: String,
    /// Target CPU architecture (`.Arch`).
    pub arch: String,
    /// Target ABI if any (`.Abi`).
    pub abi: String,
    /// Binary name (`.Binary`).
    pub binary: String,
    /// Dist directory (`.Dist`).
    pub dist: String,
    /// Snapshot mode flag (`.IsSnapshot`).
    pub is_snapshot: bool,
    /// Nightly mode flag (`.IsNightly`).
    pub is_nightly: bool,
    /// Environment variables (`.Env`).
    pub env: BTreeMap<String, String>,
}

impl TemplateContext {
    /// Converts this context into a map for `neotales_gotmpl::Template::render_typed_with_options`.
    #[must_use]
    pub fn to_map(&self) -> BTreeMap<String, TmValue> {
        let mut map = BTreeMap::new();
        map.insert(
            "ProjectName".into(),
            TmValue::String(self.project_name.clone()),
        );
        map.insert("Version".into(), TmValue::String(self.version.clone()));
        map.insert("Tag".into(), TmValue::String(self.tag.clone()));
        map.insert(
            "PreviousTag".into(),
            TmValue::String(self.previous_tag.clone()),
        );
        map.insert("Commit".into(), TmValue::String(self.commit.clone()));
        map.insert("FullCommit".into(), TmValue::String(self.commit.clone()));
        map.insert(
            "ShortCommit".into(),
            TmValue::String(self.short_commit.clone()),
        );
        map.insert("Branch".into(), TmValue::String(self.branch.clone()));
        map.insert("Os".into(), TmValue::String(self.os.clone()));
        map.insert("Arch".into(), TmValue::String(self.arch.clone()));
        map.insert("Abi".into(), TmValue::String(self.abi.clone()));
        map.insert("Binary".into(), TmValue::String(self.binary.clone()));
        map.insert("Dist".into(), TmValue::String(self.dist.clone()));
        map.insert("IsSnapshot".into(), TmValue::Bool(self.is_snapshot));
        map.insert("IsNightly".into(), TmValue::Bool(self.is_nightly));
        let env_map = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), TmValue::String(v.clone())))
            .collect();
        map.insert("Env".into(), TmValue::Map(env_map));
        map
    }
}

/// Renders a Go `text/template` string with deterministic Sprig helpers.
///
/// Strings containing no `{{` delimiters are returned unchanged without parsing.
///
/// # Errors
/// Returns an error when the template fails to parse or render.
pub fn render(source: &str, ctx: &TemplateContext) -> Result<String, Error> {
    if !source.contains("{{") {
        return Ok(source.to_owned());
    }
    let funcs = build_func_map()?;
    let template = Template::parse(source)
        .map_err(|e| Error::Invalid(format!("invalid template: {e}")))?
        .with_funcs(funcs);
    let mut options = RenderOptions::default();
    options.missing_value = MissingValueBehavior::Null;
    template
        .render_typed_with_options(&ctx.to_map(), options)
        .map_err(|e| Error::Invalid(format!("template render failed: {e}")))
}

fn build_func_map() -> Result<FuncMap, Error> {
    let mut funcs = FuncMap::new();
    let names = hermetic_names();
    funcs
        .register_group("sprig", &names, sprig_bridge)
        .map_err(|e| Error::Invalid(format!("cannot register template helpers: {e}")))?;
    Ok(funcs)
}

fn sprig_bridge(name: &str, args: &[TmValue]) -> Result<TmValue, neotales_gotmpl::Error> {
    let converted: Vec<SpValue> = args.iter().map(tm_to_sp).collect();
    let res =
        neotales_sprig::call(name, &converted).map_err(|e| neotales_gotmpl::Error::Function {
            name: name.to_owned(),
            message: e.to_string(),
        })?;
    Ok(sp_to_tm(&res))
}

fn tm_to_sp(value: &TmValue) -> SpValue {
    match value {
        TmValue::String(s) => SpValue::String(s.clone()),
        TmValue::Bool(b) => SpValue::Bool(*b),
        TmValue::Int(n) => SpValue::Int(*n),
        TmValue::Uint(n) => SpValue::Uint(*n),
        TmValue::Float(f) => SpValue::Float(*f),
        TmValue::List(items) => SpValue::List(items.iter().map(tm_to_sp).collect()),
        TmValue::Map(map) => {
            SpValue::Map(map.iter().map(|(k, v)| (k.clone(), tm_to_sp(v))).collect())
        }
        TmValue::Object { display, members } => SpValue::Object {
            display: display.clone(),
            members: members
                .iter()
                .map(|(k, v)| (k.clone(), tm_to_sp(v)))
                .collect(),
        },
        TmValue::Method { helper, receiver } => SpValue::Method {
            helper: helper.clone(),
            receiver: Box::new(tm_to_sp(receiver)),
        },
        _ => SpValue::Null,
    }
}

fn sp_to_tm(value: &SpValue) -> TmValue {
    match value {
        SpValue::String(s) => TmValue::String(s.clone()),
        SpValue::Bool(b) => TmValue::Bool(*b),
        SpValue::Int(n) => TmValue::Int(*n),
        SpValue::Uint(n) => TmValue::Uint(*n),
        SpValue::Float(f) => TmValue::Float(*f),
        SpValue::List(items) => TmValue::List(items.iter().map(sp_to_tm).collect()),
        SpValue::Map(map) => {
            TmValue::Map(map.iter().map(|(k, v)| (k.clone(), sp_to_tm(v))).collect())
        }
        SpValue::Object { display, members } => TmValue::Object {
            display: display.clone(),
            members: members
                .iter()
                .map(|(k, v)| (k.clone(), sp_to_tm(v)))
                .collect(),
        },
        SpValue::Method { helper, receiver } => TmValue::Method {
            helper: helper.clone(),
            receiver: Box::new(sp_to_tm(receiver)),
        },
        _ => TmValue::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_goreleaser_variables_and_sprig_filters() {
        let mut ctx = TemplateContext {
            project_name: "vaelpack".into(),
            version: "1.2.3".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            short_commit: "abc1234".into(),
            ..TemplateContext::default()
        };
        ctx.env.insert("CHANNEL".into(), "stable".into());

        let out = render(
            "{{ .ProjectName }}_{{ .Version }}_{{ .Os | title }}_{{ .Arch }}_{{ .Env.CHANNEL | upper }}",
            &ctx,
        )
        .unwrap();
        assert_eq!(out, "vaelpack_1.2.3_Linux_x86_64_STABLE");
    }

    #[test]
    fn passes_plain_strings_unchanged() {
        let ctx = TemplateContext::default();
        assert_eq!(
            render("hello-1.0.0.tar.gz", &ctx).unwrap(),
            "hello-1.0.0.tar.gz"
        );
    }
}
