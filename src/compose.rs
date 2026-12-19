use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Internet,
    Offline,
    ConsoleOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NatMode {
    Auto,
    Winnat,
    HnsNat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkConfig {
    pub mode: NetworkMode,
    pub nat: NatMode,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            mode: NetworkMode::Internet,
            nat: NatMode::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BootConfig {
    pub serial: bool,
    pub boot_timeout: u32,
    pub wait_ready: bool,
}

impl Default for BootConfig {
    fn default() -> Self {
        Self {
            serial: true,
            boot_timeout: 0,
            wait_ready: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SmbConfig {
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VscodeConfig {
    pub enabled: bool,
    pub alias: String,
    pub open_on_up: bool,
}

impl Default for VscodeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            alias: "open-vm-lite".to_string(),
            open_on_up: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LifecycleConfig {
    pub post_create: Vec<String>,
    pub post_start: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SandboxConfig {
    pub image: Option<PathBuf>,
    pub memory: u32,
    pub working_dir: Option<String>,
    pub network: NetworkConfig,
    pub boot: BootConfig,
    pub smb: SmbConfig,
    pub volumes: Vec<String>,
    pub ports: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub vscode: VscodeConfig,
    pub lifecycle: LifecycleConfig,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            image: None,
            memory: 512,
            working_dir: None,
            network: NetworkConfig::default(),
            boot: BootConfig::default(),
            smb: SmbConfig::default(),
            volumes: Vec::new(),
            ports: Vec::new(),
            environment: BTreeMap::new(),
            vscode: VscodeConfig::default(),
            lifecycle: LifecycleConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ComposeConfig {
    pub version: String,
    pub name: Option<String>,
    pub sandbox: SandboxConfig,
}

impl Default for ComposeConfig {
    fn default() -> Self {
        Self {
            version: "1".to_string(),
            name: None,
            sandbox: SandboxConfig::default(),
        }
    }
}

pub fn load(path: &Path) -> Result<ComposeConfig> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read compose file: {}", path.display()))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let dotenv_path = base_dir.join(".env");
    let dotenv = if dotenv_path.is_file() {
        parse_dotenv(
            &fs::read_to_string(&dotenv_path)
                .with_context(|| format!("failed to read env file: {}", dotenv_path.display()))?,
        )
    } else {
        BTreeMap::new()
    };
    let mut cfg = parse_yaml(&raw, |key| {
        std::env::var(key).ok().or_else(|| dotenv.get(key).cloned())
    })?;
    if let Some(img) = &cfg.sandbox.image {
        if img.is_relative() {
            cfg.sandbox.image = Some(base_dir.join(img));
        }
    }
    validate(&cfg)?;
    Ok(cfg)
}

pub fn parse_dotenv(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if is_valid_env_key(key) {
                out.insert(key.to_string(), unquote(v.trim()));
            }
        }
    }
    out
}

fn is_valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn strip_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if in_double => escaped = true,
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double => {
                if i == 0 || bytes[i - 1].is_ascii_whitespace() {
                    return &line[..i];
                }
            }
            _ => {}
        }
    }
    line
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return s[1..s.len() - 1].replace("''", "'");
    }
    s.to_string()
}

pub fn interpolate<F>(input: &str, lookup: &F) -> Result<String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            let start = i + 2;
            let mut end = start;
            while end < chars.len() && chars[end] != '}' {
                end += 1;
            }
            if end >= chars.len() {
                bail!("unterminated variable interpolation in '{input}'");
            }
            let expr: String = chars[start..end].iter().collect();
            let (var, default) = match expr.split_once(":-") {
                Some((v, d)) => (v.trim(), Some(d)),
                None => (expr.trim(), None),
            };
            if !is_valid_env_key(var) {
                bail!("invalid environment variable name '{var}' in interpolation");
            }
            match lookup(var) {
                Some(val) if !val.is_empty() => out.push_str(&val),
                _ => {
                    if let Some(def) = default {
                        out.push_str(def);
                    }
                }
            }
            i = end + 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn parse_bool(val: &str, line_no: usize) -> Result<bool> {
    match val.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => Ok(true),
        "false" | "no" | "off" => Ok(false),
        _ => bail!("line {line_no}: expected boolean, got '{val}'"),
    }
}

fn split_kv(text: &str, line_no: usize) -> Result<(&str, &str)> {
    let Some((k, v)) = text.split_once(':') else {
        bail!("line {line_no}: expected 'key: value', got '{text}'");
    };
    Ok((k.trim(), v.trim()))
}

pub fn parse_yaml<F>(text: &str, lookup: F) -> Result<ComposeConfig>
where
    F: Fn(&str) -> Option<String>,
{
    let mut cfg = ComposeConfig::default();
    let mut alias_explicit = false;
    let mut stack: Vec<(usize, String)> = Vec::new();

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let clean = strip_comment(raw_line).trim_end();
        if clean.trim().is_empty() {
            continue;
        }
        let indent = clean.bytes().take_while(|&b| b == b' ').count();
        if clean.as_bytes().get(indent) == Some(&b'\t') {
            bail!("line {line_no}: tabs are not supported for indentation; use spaces");
        }
        let content = &clean[indent..];

        while let Some(&(top_indent, _)) = stack.last() {
            if indent < top_indent || (indent == top_indent && !content.starts_with("- ")) {
                stack.pop();
            } else {
                break;
            }
        }

        if let Some(item) = content.strip_prefix("- ") {
            let val =
                interpolate(&unquote(item), &lookup).with_context(|| format!("line {line_no}"))?;
            let path: Vec<&str> = stack.iter().map(|(_, k)| k.as_str()).collect();
            match path.as_slice() {
                ["sandbox", "volumes"] => cfg.sandbox.volumes.push(val),
                ["sandbox", "ports"] => cfg.sandbox.ports.push(val),
                ["sandbox", "lifecycle", "post_create"] => {
                    cfg.sandbox.lifecycle.post_create.push(val)
                }
                ["sandbox", "lifecycle", "post_start"] => {
                    cfg.sandbox.lifecycle.post_start.push(val)
                }
                _ => bail!(
                    "line {line_no}: unexpected list item under '{}'",
                    path.join(".")
                ),
            }
            continue;
        }

        let (key, raw_val) = split_kv(content, line_no)?;
        if raw_val.is_empty() {
            stack.push((indent, key.to_string()));
            continue;
        }

        let val =
            interpolate(&unquote(raw_val), &lookup).with_context(|| format!("line {line_no}"))?;
        let mut path: Vec<&str> = stack.iter().map(|(_, k)| k.as_str()).collect();
        path.push(key);

        match path.as_slice() {
            ["version"] => cfg.version = val,
            ["name"] => cfg.name = Some(val),
            ["sandbox", "image"] => cfg.sandbox.image = Some(PathBuf::from(val)),
            ["sandbox", "memory"] => {
                cfg.sandbox.memory = val
                    .parse::<u32>()
                    .with_context(|| format!("line {line_no}: invalid memory '{val}'"))?;
            }
            ["sandbox", "working_dir"] => cfg.sandbox.working_dir = Some(val),
            ["sandbox", "network", "mode"] => {
                cfg.sandbox.network.mode = match val.as_str() {
                    "internet" => NetworkMode::Internet,
                    "offline" => NetworkMode::Offline,
                    "console_only" => NetworkMode::ConsoleOnly,
                    _ => bail!(
                        "line {line_no}: network.mode must be internet, offline, or console_only"
                    ),
                };
            }
            ["sandbox", "network", "nat"] => {
                cfg.sandbox.network.nat = match val.as_str() {
                    "auto" => NatMode::Auto,
                    "winnat" => NatMode::Winnat,
                    "hns_nat" => NatMode::HnsNat,
                    _ => bail!("line {line_no}: network.nat must be auto, winnat, or hns_nat"),
                };
            }
            ["sandbox", "boot", "serial"] => {
                cfg.sandbox.boot.serial = parse_bool(&val, line_no)?;
            }
            ["sandbox", "boot", "boot_timeout"] => {
                cfg.sandbox.boot.boot_timeout = val
                    .parse::<u32>()
                    .with_context(|| format!("line {line_no}: invalid boot_timeout '{val}'"))?;
            }
            ["sandbox", "boot", "wait_ready"] => {
                cfg.sandbox.boot.wait_ready = parse_bool(&val, line_no)?;
            }
            ["sandbox", "smb", "account"] => cfg.sandbox.smb.account = Some(val),
            ["sandbox", "vscode", "enabled"] => {
                cfg.sandbox.vscode.enabled = parse_bool(&val, line_no)?;
            }
            ["sandbox", "vscode", "alias"] => {
                cfg.sandbox.vscode.alias = val;
                alias_explicit = true;
            }
            ["sandbox", "vscode", "open_on_up"] => {
                cfg.sandbox.vscode.open_on_up = parse_bool(&val, line_no)?;
            }
            ["sandbox", "environment", env_key] => {
                if !is_valid_env_key(env_key) {
                    bail!("line {line_no}: invalid environment variable name '{env_key}'");
                }
                cfg.sandbox.environment.insert((*env_key).to_string(), val);
            }
            _ => bail!("line {line_no}: unknown compose key '{}'", path.join(".")),
        }
    }

    if !alias_explicit {
        if let Some(name) = &cfg.name {
            if !name.is_empty() {
                cfg.sandbox.vscode.alias = name.clone();
            }
        }
    }

    Ok(cfg)
}

pub fn validate(cfg: &ComposeConfig) -> Result<()> {
    if cfg.version != "1" {
        bail!(
            "unsupported composer.yml version '{}' (expected '1')",
            cfg.version
        );
    }
    if !(256..=2048).contains(&cfg.sandbox.memory) {
        bail!("sandbox.memory must be between 256 and 2048 MiB");
    }
    if cfg.sandbox.boot.boot_timeout > 300 {
        bail!("sandbox.boot.boot_timeout must be 0..=300");
    }
    if cfg.sandbox.network.mode == NetworkMode::ConsoleOnly && !cfg.sandbox.boot.serial {
        bail!("console_only network mode requires boot.serial: true");
    }
    if cfg.sandbox.network.mode != NetworkMode::Internet && cfg.sandbox.network.nat != NatMode::Auto
    {
        bail!("network.nat can only be set when network.mode is internet");
    }
    if let Some(dir) = &cfg.sandbox.working_dir {
        crate::validate_target(dir).context("invalid sandbox.working_dir")?;
    }
    if !cfg.sandbox.volumes.is_empty() {
        if cfg.sandbox.network.mode == NetworkMode::ConsoleOnly {
            bail!("volumes require HCN networking (network.mode cannot be console_only)");
        }
        let account = cfg.sandbox.smb.account.as_deref().unwrap_or("");
        if account.is_empty() || account.contains(['\n', '\r', ',']) {
            bail!("sandbox.smb.account is required when sandbox.volumes is non-empty");
        }
        for vol in &cfg.sandbox.volumes {
            crate::parse_volume_spec(vol, false)
                .with_context(|| format!("invalid volume '{vol}'"))?;
        }
    }
    for port in &cfg.sandbox.ports {
        crate::parse_port_mapping(port).with_context(|| format!("invalid port '{port}'"))?;
    }
    if cfg.sandbox.vscode.enabled {
        crate::vscode::validate_alias(&cfg.sandbox.vscode.alias)
            .context("invalid sandbox.vscode.alias")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repo_composer_yml() {
        let cfg = load(Path::new("composer.yml")).unwrap();
        assert_eq!(cfg.version, "1");
        assert_eq!(cfg.name.as_deref(), Some("mgm-dev"));
        assert_eq!(cfg.sandbox.memory, 1024);
        assert_eq!(
            cfg.sandbox.working_dir.as_deref(),
            Some("/workspace/mgm-game")
        );
        assert_eq!(cfg.sandbox.network.mode, NetworkMode::Internet);
        assert_eq!(cfg.sandbox.network.nat, NatMode::Auto);
        assert_eq!(cfg.sandbox.smb.account.as_deref(), Some("sandbox-smb"));
        assert_eq!(
            cfg.sandbox.volumes,
            vec!["/mnt/c/Workspace/SourceCode/mgm-game:/workspace/mgm-game"]
        );
        assert_eq!(cfg.sandbox.ports, vec!["3000:3000", "8080:8080"]);
        assert_eq!(
            cfg.sandbox.environment.get("NODE_ENV").map(String::as_str),
            Some("development")
        );
        assert!(cfg.sandbox.vscode.enabled);
        assert_eq!(cfg.sandbox.vscode.alias, "mgm-dev");
        assert_eq!(cfg.sandbox.lifecycle.post_create.len(), 1);
        assert_eq!(cfg.sandbox.lifecycle.post_start.len(), 1);
    }

    #[test]
    fn interpolates_env_and_defaults() {
        let yaml = r#"
version: "1"
name: ${PROJECT_NAME:-fallback-dev}
sandbox:
  memory: 512
  smb:
    account: ${SMB_USER:-sandbox-smb}
  volumes:
    - ${WORKSPACE_ROOT:-/mnt/c/Workspace}/mgm-game:/workspace/mgm-game
  ports:
    - "${APP_PORT:-3000}:3000"
"#;
        let mut vars = BTreeMap::new();
        vars.insert("WORKSPACE_ROOT".to_string(), "/mnt/d/Code".to_string());
        vars.insert("APP_PORT".to_string(), "4000".to_string());
        let cfg = parse_yaml(yaml, |k| vars.get(k).cloned()).unwrap();
        validate(&cfg).unwrap();
        assert_eq!(cfg.name.as_deref(), Some("fallback-dev"));
        assert_eq!(cfg.sandbox.vscode.alias, "fallback-dev");
        assert_eq!(
            cfg.sandbox.volumes,
            vec!["/mnt/d/Code/mgm-game:/workspace/mgm-game"]
        );
        assert_eq!(cfg.sandbox.ports, vec!["4000:3000"]);
    }

    #[test]
    fn rejects_invalid_memory_and_missing_smb_account() {
        let bad_mem = "version: \"1\"\nsandbox:\n  memory: 64\n";
        let cfg = parse_yaml(bad_mem, |_| None).unwrap();
        assert!(validate(&cfg).is_err());

        let missing_smb = "version: \"1\"\nsandbox:\n  volumes:\n    - /mnt/c/app:/workspace/app\n";
        let cfg = parse_yaml(missing_smb, |_| None).unwrap();
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn dotenv_parser_handles_quotes_and_export() {
        let env = parse_dotenv(
            "# comment\nexport WORKSPACE_ROOT=\"/mnt/c/Work\"\nAPP_PORT='8081'\nEMPTY=\n",
        );
        assert_eq!(
            env.get("WORKSPACE_ROOT").map(String::as_str),
            Some("/mnt/c/Work")
        );
        assert_eq!(env.get("APP_PORT").map(String::as_str), Some("8081"));
        assert_eq!(env.get("EMPTY").map(String::as_str), Some(""));
    }
}
