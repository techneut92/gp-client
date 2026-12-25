//! Generates `$OUT_DIR/i18n_gen.rs` from the inlang catalogs in `i18n/` (design 1.12).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

const RESERVED: &[&str] = &[
  "abstract",
  "as",
  "async",
  "await",
  "become",
  "box",
  "break",
  "const",
  "continue",
  "crate",
  "do",
  "dyn",
  "else",
  "enum",
  "extern",
  "false",
  "final",
  "fn",
  "for",
  "gen",
  "if",
  "impl",
  "in",
  "let",
  "loop",
  "macro",
  "match",
  "mod",
  "move",
  "mut",
  "override",
  "priv",
  "pub",
  "ref",
  "return",
  "self",
  "static",
  "struct",
  "super",
  "trait",
  "true",
  "try",
  "type",
  "typeof",
  "unsafe",
  "unsized",
  "use",
  "virtual",
  "where",
  "while",
  "yield",
  "keys",
  "message_count",
  "tests",
  "Locale",
];

enum Segment {
  Text(String),
  Param(String),
}

struct Message {
  segments: Vec<Segment>,
}

impl Message {
  fn params(&self) -> Vec<&str> {
    let mut seen = Vec::new();
    for segment in &self.segments {
      if let Segment::Param(name) = segment
        && !seen.contains(&name.as_str())
      {
        seen.push(name.as_str());
      }
    }
    seen
  }

  fn plain(&self) -> String {
    self
      .segments
      .iter()
      .map(|s| match s {
        Segment::Text(t) => t.clone(),
        Segment::Param(p) => format!("{{{p}}}"),
      })
      .collect()
  }

  /// The message as a `format!` string literal whose placeholders capture the parameters by name.
  fn format_literal(&self) -> String {
    let mut pattern = String::new();
    for segment in &self.segments {
      match segment {
        Segment::Text(t) => pattern.push_str(&t.replace('{', "{{").replace('}', "}}")),
        Segment::Param(p) => write!(pattern, "{{{p}}}").unwrap(),
      }
    }
    format!("{pattern:?}")
  }

  fn text_literal(&self) -> String {
    format!("{:?}", self.plain())
  }
}

fn is_identifier(name: &str) -> bool {
  let mut chars = name.chars();
  chars.next().is_some_and(|c| c.is_ascii_lowercase())
    && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    && !RESERVED.contains(&name)
}

fn parse(key: &str, locale: &str, text: &str) -> Result<Message, String> {
  let at = || format!("{locale}.json, key `{key}`");
  let mut segments = Vec::new();
  let mut literal = String::new();
  let mut chars = text.chars();
  while let Some(c) = chars.next() {
    match c {
      '\\' => match chars.next() {
        Some(e @ ('{' | '}' | '\\')) => literal.push(e),
        other => {
          return Err(format!(
            "{}: unknown escape `\\{}`",
            at(),
            other.map(String::from).unwrap_or_default()
          ));
        }
      },
      '{' => {
        let mut name = String::new();
        loop {
          match chars.next() {
            Some('}') => break,
            Some(c) => name.push(c),
            None => return Err(format!("{}: unmatched `{{`", at())),
          }
        }
        if name.starts_with('#') || name.starts_with('/') {
          return Err(format!(
            "{}: markup `{{{name}}}` is not supported; compose rich text from keys",
            at()
          ));
        }
        if !is_identifier(&name) {
          return Err(format!(
            "{}: placeholder `{{{name}}}` must match [a-z][a-z0-9_]* and not be reserved",
            at()
          ));
        }
        if !literal.is_empty() {
          segments.push(Segment::Text(std::mem::take(&mut literal)));
        }
        segments.push(Segment::Param(name));
      }
      '}' => return Err(format!("{}: unmatched `}}`", at())),
      c => literal.push(c),
    }
  }
  if !literal.is_empty() {
    segments.push(Segment::Text(literal));
  }
  Ok(Message { segments })
}

fn camel(key: &str) -> String {
  key
    .split('_')
    .map(|part| {
      let mut chars = part.chars();
      chars
        .next()
        .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
        .unwrap_or_default()
    })
    .collect()
}

struct Project {
  locales: Vec<String>,
  base: usize,
  files: Vec<PathBuf>,
}

fn read(path: &Path) -> Result<String, String> {
  std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse_json(path: &Path, text: &str) -> Result<Value, String> {
  serde_json::from_str(text).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_json(path: &Path) -> Result<Value, String> {
  parse_json(path, &read(path)?)
}

fn project(settings: &Path) -> Result<Project, String> {
  let json = read_json(settings)?;
  let base = json["baseLocale"].as_str().ok_or("settings.json: no baseLocale")?;
  let locales: Vec<String> = json["locales"]
    .as_array()
    .ok_or("settings.json: no locales")?
    .iter()
    .map(|l| {
      l.as_str()
        .map(str::to_owned)
        .ok_or("settings.json: a locale is not a string")
    })
    .collect::<Result<_, _>>()?;
  for locale in &locales {
    if !is_identifier(locale) {
      return Err(format!("settings.json: locale `{locale}` is not a lower-case code"));
    }
  }
  let base = locales
    .iter()
    .position(|l| l == base)
    .ok_or("settings.json: baseLocale is not in locales")?;
  let pattern = json["plugin.inlang.messageFormat"]["pathPattern"]
    .as_str()
    .filter(|p| p.contains("{locale}"))
    .ok_or("settings.json: pathPattern with {locale} missing")?;
  let files = locales
    .iter()
    .map(|l| inlang_path(settings, &pattern.replace("{locale}", l)))
    .collect::<Result<_, _>>()?;
  Ok(Project { locales, base, files })
}

/// A path in the project settings, resolved as inlang does: from the directory that holds
/// `project.inlang`, not from `project.inlang` itself.
fn inlang_path(settings: &Path, relative: &str) -> Result<PathBuf, String> {
  let root = settings
    .parent()
    .and_then(Path::parent)
    .ok_or("project.inlang has no parent directory")?;
  Ok(root.join(relative))
}

type Catalog = BTreeMap<String, Message>;

fn catalog(locale: &str, path: &Path) -> Result<Catalog, String> {
  let text = read(path)?;
  sorted(locale, &text)?;
  entries(locale, &parse_json(path, &text)?)
}

/// The top-level keys of a catalog in file order, which serde_json's own map does not keep.
struct FileOrder(Vec<String>);

impl<'de> Deserialize<'de> for FileOrder {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct Keys;
    impl<'de> Visitor<'de> for Keys {
      type Value = FileOrder;

      fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an object")
      }

      fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<FileOrder, A::Error> {
        let mut keys = Vec::new();
        while let Some((key, IgnoredAny)) = map.next_entry::<String, IgnoredAny>()? {
          keys.push(key);
        }
        Ok(FileOrder(keys))
      }
    }
    deserializer.deserialize_map(Keys)
  }
}

/// The catalogs are shared files kept sorted by key (design 8.1), so every unit inserts a key at the
/// same place in each of them; a duplicate key fails too.
fn sorted(locale: &str, text: &str) -> Result<(), String> {
  let FileOrder(keys) = serde_json::from_str(text).map_err(|e| format!("{locale}.json: {e}"))?;
  match keys.windows(2).find(|pair| pair[0] >= pair[1]) {
    None => Ok(()),
    Some(pair) if pair[0] == pair[1] => Err(format!("{locale}.json: `{}` appears twice", pair[1])),
    Some(pair) => Err(format!(
      "{locale}.json: `{}` comes after `{}`; keep the keys sorted",
      pair[1], pair[0]
    )),
  }
}

fn entries(locale: &str, json: &Value) -> Result<Catalog, String> {
  let object = json
    .as_object()
    .ok_or_else(|| format!("{locale}.json: not an object"))?;
  let mut out = Catalog::new();
  for (key, value) in object {
    if key == "$schema" {
      continue;
    }
    if !is_identifier(key) {
      return Err(format!(
        "{locale}.json: key `{key}` must match [a-z][a-z0-9_]* and not be reserved"
      ));
    }
    let text = match value {
      Value::String(s) => s,
      Value::Array(_) => {
        return Err(format!(
          "{locale}.json, key `{key}`: variant messages are not supported; use separate keys"
        ));
      }
      _ => return Err(format!("{locale}.json, key `{key}`: the value is not a string")),
    };
    out.insert(key.clone(), parse(key, locale, text)?);
  }
  Ok(out)
}

fn check(project: &Project, catalogs: &[Catalog]) -> Result<(), String> {
  let base = &catalogs[project.base];
  let base_name = &project.locales[project.base];
  let mut errors = Vec::new();
  for (locale, catalog) in project.locales.iter().zip(catalogs) {
    for key in base.keys().filter(|k| !catalog.contains_key(*k)) {
      errors.push(format!("{locale}.json: missing `{key}`"));
    }
    for key in catalog.keys().filter(|k| !base.contains_key(*k)) {
      errors.push(format!("{locale}.json: `{key}` is not in {base_name}.json"));
    }
    for (key, message) in catalog {
      if let Some(english) = base.get(key) {
        let want: BTreeSet<_> = english.params().into_iter().collect();
        let have: BTreeSet<_> = message.params().into_iter().collect();
        if want != have {
          errors.push(format!(
            "{locale}.json, key `{key}`: placeholders {have:?}, {base_name} has {want:?}"
          ));
        }
      }
    }
  }
  if errors.is_empty() {
    Ok(())
  } else {
    Err(errors.join("\n"))
  }
}

/// Per locale, the keys whose text is the English text and that `explained` does not list for it.
fn untranslated<'a>(
  project: &'a Project,
  catalogs: &'a [Catalog],
  explained: &[BTreeSet<String>],
) -> Vec<(&'a str, Vec<&'a str>)> {
  let base = &catalogs[project.base];
  project
    .locales
    .iter()
    .zip(catalogs)
    .enumerate()
    .filter(|(i, _)| *i != project.base)
    .map(|(i, (locale, catalog))| {
      let keys: Vec<&str> = catalog
        .iter()
        .filter(|(k, m)| !explained[i].contains(k.as_str()) && base[k.as_str()].plain() == m.plain())
        .map(|(k, _)| k.as_str())
        .collect();
      (locale.as_str(), keys)
    })
    .filter(|(_, keys)| !keys.is_empty())
    .collect()
}

fn warn(project: &Project, catalogs: &[Catalog], explained: &[BTreeSet<String>]) {
  for (locale, keys) in untranslated(project, catalogs, explained) {
    println!(
      "cargo:warning={locale}: {} values identical to English and not in {SAME_AS_ENGLISH}: {}",
      keys.len(),
      keys.join(", ")
    );
  }
  let base = &catalogs[project.base];
  for (i, (locale, catalog)) in project.locales.iter().zip(catalogs).enumerate() {
    if i == project.base {
      continue;
    }
    let long: Vec<&str> = catalog
      .iter()
      .filter(|(k, m)| m.plain().chars().count() > 2 * base[k.as_str()].plain().chars().count())
      .map(|(k, _)| k.as_str())
      .collect();
    if !long.is_empty() {
      println!(
        "cargo:warning={locale}: {} values longer than twice the English: {}",
        long.len(),
        long.join(", ")
      );
    }
  }
}

/// The list of keys no code calls yet, next to the catalogs.
const PENDING: &str = "pending-keys.txt";

/// Put on a pending key's function (and its argument struct): the build fails as soon as code calls
/// the key while it is still listed, and every unlisted key falls under the crate's `dead_code`, so a
/// key that nothing calls fails the build by its own name (design 1.12).
fn pending_attribute(key: &str) -> String {
  format!(
    "#[cfg_attr(not(test), expect(dead_code, reason = \"no code calls `{key}` yet; take it off i18n/{PENDING} \
     once one does\"))]\n"
  )
}

/// The list of keys whose text is the English text on purpose, each with its languages and the reason.
const SAME_AS_ENGLISH: &str = "same-as-english.txt";

/// The lines of a key list next to the catalogs as the key and the rest of the line: one key per line,
/// sorted, each a key of the base catalog; blank lines and lines starting with `#` are skipped.
fn listed<'a>(file: &str, text: &'a str, base_name: &str, base: &Catalog) -> Result<Vec<(&'a str, &'a str)>, String> {
  let entries: Vec<(&str, &str)> = text
    .lines()
    .map(str::trim)
    .filter(|l| !l.is_empty() && !l.starts_with('#'))
    .map(|l| {
      l.split_once(char::is_whitespace)
        .map_or((l, ""), |(k, rest)| (k, rest.trim()))
    })
    .collect();
  let mut errors: Vec<String> = entries
    .iter()
    .filter(|(k, _)| !base.contains_key(*k))
    .map(|(k, _)| format!("{file}: `{k}` is not in {base_name}.json"))
    .collect();
  errors.extend(entries.windows(2).filter(|pair| pair[0].0 >= pair[1].0).map(|pair| {
    if pair[0].0 == pair[1].0 {
      format!("{file}: `{}` appears twice", pair[1].0)
    } else {
      format!(
        "{file}: `{}` comes after `{}`; keep the keys sorted",
        pair[1].0, pair[0].0
      )
    }
  }));
  if errors.is_empty() {
    Ok(entries)
  } else {
    Err(errors.join("\n"))
  }
}

/// The keys of the pending list.
fn pending(text: &str, base_name: &str, base: &Catalog) -> Result<BTreeSet<String>, String> {
  Ok(
    listed(PENDING, text, base_name, base)?
      .into_iter()
      .map(|(k, _)| k.to_owned())
      .collect(),
  )
}

/// Per locale, the keys of the same-as-English list. A line names the languages that keep the English text
/// and why; one that has another text fails, so the list never hides a text that has since been translated.
fn same_as_english(text: &str, project: &Project, catalogs: &[Catalog]) -> Result<Vec<BTreeSet<String>>, String> {
  let base = &catalogs[project.base];
  let base_name = &project.locales[project.base];
  let others = || project.locales.iter().filter(|locale| *locale != base_name);
  let mut explained = vec![BTreeSet::new(); catalogs.len()];
  let mut errors = Vec::new();
  for (key, rest) in listed(SAME_AS_ENGLISH, text, base_name, base)? {
    let Some((named, _reason)) = rest.split_once(char::is_whitespace) else {
      errors.push(format!("{SAME_AS_ENGLISH}: `{key}` needs its languages and a reason"));
      continue;
    };
    let named: Vec<&str> = if named == "all" {
      others().map(String::as_str).collect()
    } else {
      named.split(',').collect()
    };
    for locale in named {
      if !others().any(|other| other == locale) {
        errors.push(format!(
          "{SAME_AS_ENGLISH}: `{key}` names `{locale}`, which is no language"
        ));
        continue;
      }
      let at = project.locales.iter().position(|l| l == locale).expect("a language");
      if catalogs[at][key].plain() == base[key].plain() {
        explained[at].insert(key.to_owned());
      } else {
        errors.push(format!(
          "{SAME_AS_ENGLISH}: `{key}` is translated in `{locale}`; take that off"
        ));
      }
    }
  }
  if errors.is_empty() {
    Ok(explained)
  } else {
    Err(errors.join("\n"))
  }
}

fn generate(project: &Project, catalogs: &[Catalog], pending: &BTreeSet<String>) -> String {
  let variants: Vec<String> = project.locales.iter().map(|l| camel(l)).collect();
  let base = &catalogs[project.base];
  let mut out = String::from("// Generated by build.rs from i18n/messages. Do not edit.\n\n");

  out.push_str("#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]\npub enum Locale {\n");
  for (i, v) in variants.iter().enumerate() {
    if i == project.base {
      out.push_str("  #[default]\n");
    }
    writeln!(out, "  {v},").unwrap();
  }
  out.push_str("}\n\nimpl Locale {\n");
  let all = variants
    .iter()
    .map(|v| format!("Locale::{v}"))
    .collect::<Vec<_>>()
    .join(", ");
  writeln!(out, "  pub const ALL: [Locale; {}] = [{all}];", variants.len()).unwrap();
  writeln!(out, "  pub const BASE: Locale = Locale::{};\n", variants[project.base]).unwrap();
  out.push_str("  pub const fn code(self) -> &'static str {\n    match self {\n");
  for (v, l) in variants.iter().zip(&project.locales) {
    writeln!(out, "      Locale::{v} => {l:?},").unwrap();
  }
  out.push_str("    }\n  }\n\n  pub fn from_code(code: &str) -> Option<Locale> {\n    match code {\n");
  for (v, l) in variants.iter().zip(&project.locales) {
    writeln!(out, "      {l:?} => Some(Locale::{v}),").unwrap();
  }
  out.push_str("      _ => None,\n    }\n  }\n}\n");

  for (key, english) in base {
    let params = english.params();
    let arms = |body: &dyn Fn(&Message) -> String| -> String {
      let mut arms = String::new();
      for (v, catalog) in variants.iter().zip(catalogs) {
        writeln!(arms, "    Locale::{v} => {},", body(&catalog[key])).unwrap();
      }
      arms
    };
    let attribute = if pending.contains(key) {
      pending_attribute(key)
    } else {
      String::new()
    };
    out.push('\n');
    out.push_str(&attribute);
    match params.len() {
      0 => {
        writeln!(
          out,
          "pub(crate) fn {key}() -> &'static str {{\n  match super::current() {{"
        )
        .unwrap();
        out.push_str(&arms(&|m| m.text_literal()));
      }
      1 => {
        let p = params[0];
        writeln!(
          out,
          "pub(crate) fn {key}({p}: impl ::std::fmt::Display) -> String {{\n  match super::current() {{"
        )
        .unwrap();
        out.push_str(&arms(&|m| format!("format!({})", m.format_literal())));
      }
      _ => {
        let name = camel(key);
        let generics: Vec<String> = (0..params.len()).map(|i| format!("T{i}")).collect();
        let fields: Vec<String> = params
          .iter()
          .zip(&generics)
          .map(|(p, g)| format!("pub {p}: {g}"))
          .collect();
        let bounds: Vec<String> = generics.iter().map(|g| format!("{g}: ::std::fmt::Display")).collect();
        writeln!(
          out,
          "pub(crate) struct {name}<{}> {{ {} }}\n",
          generics.join(", "),
          fields.join(", ")
        )
        .unwrap();
        out.push_str(&attribute);
        writeln!(
          out,
          "pub(crate) fn {key}<{}>(args: {name}<{}>) -> String {{\n  let {name} {{ {} }} = args;\n  match super::current() {{",
          bounds.join(", "),
          generics.join(", "),
          params.join(", ")
        )
        .unwrap();
        out.push_str(&arms(&|m| format!("format!({})", m.format_literal())));
      }
    }
    out.push_str("  }\n}\n");
  }

  let keys: Vec<String> = base.keys().map(|k| format!("{k:?}")).collect();
  writeln!(
    out,
    "\n#[cfg(test)]\npub(crate) fn keys() -> &'static [&'static str] {{\n  &[{}]\n}}\n",
    keys.join(", ")
  )
  .unwrap();
  writeln!(
    out,
    "#[cfg(test)]\npub(crate) const fn message_count() -> usize {{\n  {}\n}}",
    base.len()
  )
  .unwrap();

  out.push_str(
    "\n#[cfg(test)]\nmod tests {\n  use super::*;\n\n  #[test]\n  fn every_message_resolves_in_every_locale() {\n",
  );
  out.push_str("    for locale in Locale::ALL {\n      super::super::with_locale(locale, || {\n        let texts: Vec<String> = vec![\n");
  for (key, english) in base {
    let params = english.params();
    let call = match params.len() {
      0 => format!("{key}().to_owned()"),
      1 => format!("{key}(\"x\")"),
      _ => {
        let fields: Vec<String> = params.iter().map(|p| format!("{p}: \"x\"")).collect();
        format!("{key}({} {{ {} }})", camel(key), fields.join(", "))
      }
    };
    writeln!(out, "          {call},").unwrap();
  }
  out.push_str("        ];\n        assert_eq!(texts.len(), message_count());\n");
  out.push_str("        for (key, text) in keys().iter().zip(&texts) {\n");
  out.push_str("          assert!(!text.is_empty() && !text.contains('{'), \"{key} in {locale:?}: {text}\");\n");
  out.push_str("        }\n      });\n    }\n  }\n}\n");
  out
}

/// The icon and the version of the programs. The tests of the generator take this file in without the crate.
#[cfg(all(windows, not(test)))]
fn resources(manifest: &Path) {
  let file = manifest.join("../../packaging/windows/gp-client.rc");
  println!("cargo:rerun-if-changed={}", file.display());
  println!(
    "cargo:rerun-if-changed={}",
    manifest.join("../../assets/icons/gp-client.ico").display()
  );
  let version = |name: &str| std::env::var(name).expect("cargo sets the version");
  let macros = [
    format!("APP_MAJOR={}", version("CARGO_PKG_VERSION_MAJOR")),
    format!("APP_MINOR={}", version("CARGO_PKG_VERSION_MINOR")),
    format!("APP_PATCH={}", version("CARGO_PKG_VERSION_PATCH")),
    format!("APP_VERSION=\"{}\"", version("DEP_GP_CLIENT_VERSION")),
  ];
  embed_resource::compile(&file, embed_resource::ParamsMacros(macros))
    .manifest_required()
    .expect("the resources compile");
}

fn main() {
  let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
  #[cfg(all(windows, not(test)))]
  resources(&manifest);
  let i18n = manifest.join("../../i18n");
  let settings = i18n.join("project.inlang/settings.json");
  let pending_file = i18n.join(PENDING);
  let same_file = i18n.join(SAME_AS_ENGLISH);
  println!("cargo:rerun-if-changed={}", settings.display());
  println!("cargo:rerun-if-changed={}", pending_file.display());
  println!("cargo:rerun-if-changed={}", same_file.display());
  let result = project(&settings).and_then(|project| {
    for file in &project.files {
      println!("cargo:rerun-if-changed={}", file.display());
    }
    let catalogs = project
      .locales
      .iter()
      .zip(&project.files)
      .map(|(locale, file)| catalog(locale, file))
      .collect::<Result<Vec<_>, _>>()?;
    check(&project, &catalogs)?;
    let pending = pending(
      &read(&pending_file)?,
      &project.locales[project.base],
      &catalogs[project.base],
    )?;
    let explained = same_as_english(&read(&same_file)?, &project, &catalogs)?;
    warn(&project, &catalogs, &explained);
    if !pending.is_empty() {
      println!("cargo:warning={PENDING}: {} keys no code calls yet", pending.len());
    }
    Ok(generate(&project, &catalogs, &pending))
  });
  match result {
    Ok(code) => {
      let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("i18n_gen.rs");
      std::fs::write(&out, code).unwrap_or_else(|e| panic!("writing {}: {e}", out.display()));
    }
    Err(errors) => {
      for line in errors.lines() {
        println!("cargo:warning={line}");
      }
      panic!("the i18n catalogs failed the checks:\n{errors}");
    }
  }
}

/// Compiled into the app's tests through `i18n.rs`; a build script itself has no test harness.
#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  fn error(text: &str) -> String {
    parse("k", "en", text).err().expect("rejected")
  }

  fn project() -> Project {
    Project {
      locales: vec!["en".into(), "nl".into()],
      base: 0,
      files: Vec::new(),
    }
  }

  fn catalogs(en: Value, nl: Value) -> Result<(), String> {
    check(&project(), &[entries("en", &en)?, entries("nl", &nl)?])
  }

  #[test]
  fn texts_parse_into_text_and_placeholders() {
    let message = parse("k", "en", r"Hi {name}, \{literal\} {name} {count}").unwrap();
    assert_eq!(message.params(), ["name", "count"]);
    assert_eq!(message.plain(), "Hi {name}, {literal} {name} {count}");
    assert_eq!(message.format_literal(), r#""Hi {name}, {{literal}} {name} {count}""#);
  }

  #[test]
  fn malformed_texts_fail_with_their_location() {
    assert_eq!(error("a {b"), "en.json, key `k`: unmatched `{`");
    assert_eq!(error("a } b"), "en.json, key `k`: unmatched `}`");
    assert_eq!(error(r"a \n"), "en.json, key `k`: unknown escape `\\n`");
    assert!(error("{#b}bold{/b}").contains("markup `{#b}` is not supported"));
    assert!(error("{Name}").contains("placeholder `{Name}` must match"));
    assert!(error("{keys}").contains("not be reserved"));
  }

  #[test]
  fn catalog_values_must_be_plain_strings_under_identifier_keys() {
    let variant = entries("nl", &json!({ "k": [{ "match": {} }] })).err().unwrap();
    assert!(variant.contains("variant messages are not supported"), "{variant}");
    assert!(
      entries("nl", &json!({ "k": 1 }))
        .err()
        .unwrap()
        .contains("not a string")
    );
    assert!(
      entries("nl", &json!({ "Bad": "x" }))
        .err()
        .unwrap()
        .contains("key `Bad` must match")
    );
    assert!(entries("nl", &json!({ "$schema": "s", "k": "x" })).is_ok());
  }

  #[test]
  fn paths_resolve_from_the_directory_that_holds_the_project_as_in_inlang() {
    let resolved = inlang_path(
      Path::new("/website/project.inlang/settings.json"),
      "./local-plugins/x.js",
    );
    assert_eq!(resolved.unwrap(), Path::new("/website/local-plugins/x.js"));
  }

  #[test]
  fn the_project_settings_find_the_catalogs_where_inlang_does() {
    let i18n = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../i18n");
    let project = super::project(&i18n.join("project.inlang/settings.json")).unwrap();
    assert_eq!(project.locales[project.base], "en");
    let mut catalogs = Vec::new();
    for (locale, file) in project.locales.iter().zip(&project.files) {
      assert!(file.is_file(), "{} does not exist", file.display());
      catalogs.push(catalog(locale, file).unwrap());
    }
    pending(&read(&i18n.join(PENDING)).unwrap(), "en", &catalogs[project.base]).unwrap();
    same_as_english(&read(&i18n.join(SAME_AS_ENGLISH)).unwrap(), &project, &catalogs).unwrap();
  }

  fn base() -> Catalog {
    entries("en", &json!({ "a": "x", "b": "{n}", "c": "{n} {m}" })).unwrap()
  }

  fn keys(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|k| (*k).to_owned()).collect()
  }

  #[test]
  fn the_pending_list_holds_sorted_keys_of_the_base_catalog() {
    let base = base();
    assert_eq!(
      pending("# no code calls these\n\na\n  c\n", "en", &base),
      Ok(keys(&["a", "c"]))
    );
    assert_eq!(
      pending("a\nz\n", "en", &base),
      Err("pending-keys.txt: `z` is not in en.json".into())
    );
    assert_eq!(
      pending("b\na\n", "en", &base),
      Err("pending-keys.txt: `a` comes after `b`; keep the keys sorted".into())
    );
    assert_eq!(
      pending("a\na\n", "en", &base),
      Err("pending-keys.txt: `a` appears twice".into())
    );
  }

  #[test]
  fn the_same_as_english_list_explains_texts_left_in_english() {
    let en = entries("en", &json!({ "a": "GP", "b": "Back", "c": "Cut" })).unwrap();
    let nl = entries("nl", &json!({ "a": "GP", "b": "Back", "c": "Knippen" })).unwrap();
    let sco = entries("sco", &json!({ "a": "GP", "b": "Back", "c": "Cut" })).unwrap();
    let project = Project {
      locales: vec!["en".into(), "nl".into(), "sco".into()],
      ..project()
    };
    let catalogs = [en, nl, sco];
    let list = |text: &str| same_as_english(text, &project, &catalogs);
    let explained = list("# why\na all product name\nb sco same word\n").unwrap();
    assert_eq!(explained, [keys(&[]), keys(&["a"]), keys(&["a", "b"])]);
    assert_eq!(
      untranslated(&project, &catalogs, &explained),
      [("nl", vec!["b"]), ("sco", vec!["c"])]
    );
    for (text, error) in [
      ("a\n", "`a` needs its languages and a reason"),
      ("a all\n", "`a` needs its languages and a reason"),
      ("a product name\n", "`a` names `product`, which is no language"),
      ("a en,nl why\n", "`a` names `en`, which is no language"),
      ("c nl,sco why\n", "`c` is translated in `nl`; take that off"),
      ("c all why\n", "`c` is translated in `nl`; take that off"),
      ("b sco why\na all why\n", "`a` comes after `b`; keep the keys sorted"),
    ] {
      assert_eq!(list(text), Err(format!("same-as-english.txt: {error}")), "{text:?}");
    }
  }

  #[test]
  fn only_listed_keys_carry_the_dead_code_expectation() {
    let nl = entries("nl", &json!({ "a": "x", "b": "{n}", "c": "{m} {n}" })).unwrap();
    let code = generate(&project(), &[base(), nl], &keys(&["a", "c"]));
    let (a, c) = (pending_attribute("a"), pending_attribute("c"));
    assert!(a.contains("no code calls `a` yet; take it off i18n/pending-keys.txt once one does"));
    assert!(code.contains(&format!("\n{a}pub(crate) fn a() ")));
    assert!(code.contains(&format!("\n{c}pub(crate) struct C<")));
    assert!(code.contains(&format!("\n{c}pub(crate) fn c<")));
    assert!(code.contains("\n\npub(crate) fn b(n: "));
    assert_eq!(code.matches("dead_code").count(), 3);
    assert!(!code.contains("allow("));
  }

  /// Items in `source` that expect to be dead code, however rustfmt wrapped the attribute.
  fn dead_code_expectations(source: &str) -> usize {
    let squeezed: String = source.chars().filter(|c| !c.is_whitespace()).collect();
    squeezed.matches("expect(dead_code").count()
  }

  #[test]
  fn wrapped_dead_code_expectations_count_too() {
    let source = "#[cfg_attr(not(test), expect(dead_code, reason = \"a\"))]\nfn a() {}\n\
                  #[cfg_attr(\n  not(test),\n  expect(\n    dead_code,\n    reason = \"b\"\n  )\n)]\nfn b() {}\n\
                  #[allow(dead_code, reason = \"c\")]\nfn c() {}\n";
    assert_eq!(dead_code_expectations(source), 2);
  }

  /// An item that expects to be dead code keeps the keys it calls out of the dead-code gate, as a
  /// pending key does, so at release neither may remain (X1 runs this before the tag).
  #[test]
  #[ignore = "release check: cargo test -p gp-client at_release -- --ignored"]
  fn at_release_nothing_is_pending() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let i18n = root.join("../../i18n");
    let project = super::project(&i18n.join("project.inlang/settings.json")).unwrap();
    let base = catalog("en", &project.files[project.base]).unwrap();
    let keys = pending(&read(&i18n.join(PENDING)).unwrap(), "en", &base).unwrap();
    let mut dirs = vec![root.join("src")];
    let mut found = Vec::new();
    while let Some(dir) = dirs.pop() {
      for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
          dirs.push(path);
        } else if path.extension().is_some_and(|e| e == "rs") {
          let count = dead_code_expectations(&read(&path).unwrap());
          if count > 0 {
            found.push(format!("{}: {count}", path.display()));
          }
        }
      }
    }
    assert!(
      keys.is_empty() && found.is_empty(),
      "i18n/{PENDING} still lists {keys:?}\nitems still expect to be dead code:\n{}",
      found.join("\n")
    );
  }

  /// No text is left in English unless i18n/same-as-english.txt says why (design 1.12, 8.6).
  #[test]
  #[ignore = "release check: cargo test -p gp-client at_release -- --ignored"]
  fn at_release_every_text_is_translated_or_explained() {
    let i18n = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../i18n");
    let project = super::project(&i18n.join("project.inlang/settings.json")).unwrap();
    let catalogs: Vec<Catalog> = project
      .locales
      .iter()
      .zip(&project.files)
      .map(|(locale, file)| catalog(locale, file).unwrap())
      .collect();
    let explained = same_as_english(&read(&i18n.join(SAME_AS_ENGLISH)).unwrap(), &project, &catalogs).unwrap();
    let left = untranslated(&project, &catalogs, &explained);
    assert!(left.is_empty(), "texts identical to English: {left:?}");
  }

  #[test]
  fn catalogs_must_be_sorted_by_key_in_the_file() {
    assert_eq!(
      sorted("nl", r#"{ "$schema": "s", "a": "x", "a_b": "y", "ab": "z" }"#),
      Ok(())
    );
    assert_eq!(
      sorted("nl", r#"{ "$schema": "s", "a": "x", "c": "y", "b": "z" }"#),
      Err("nl.json: `b` comes after `c`; keep the keys sorted".into())
    );
    assert_eq!(
      sorted("nl", r#"{ "a": "x", "$schema": "s" }"#),
      Err("nl.json: `$schema` comes after `a`; keep the keys sorted".into())
    );
    assert_eq!(
      sorted("fy", r#"{ "a": "x", "a": "y" }"#),
      Err("fy.json: `a` appears twice".into())
    );
    assert!(sorted("en", "[]").unwrap_err().starts_with("en.json: "));
  }

  #[test]
  fn locales_need_the_same_keys_and_placeholders() {
    assert!(catalogs(json!({ "a": "{x}" }), json!({ "a": "{x} nl" })).is_ok());
    let missing = catalogs(json!({ "a": "x", "b": "y" }), json!({ "a": "x", "c": "z" })).unwrap_err();
    assert_eq!(missing, "nl.json: missing `b`\nnl.json: `c` is not in en.json");
    let placeholders = catalogs(json!({ "a": "{x}" }), json!({ "a": "{y}" })).unwrap_err();
    assert!(
      placeholders.contains("nl.json, key `a`: placeholders"),
      "{placeholders}"
    );
  }
}
