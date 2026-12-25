//! Render units during analysis. Only the deployment command may activate them.
use super::*;

#[derive(Tyle)]
enum ServiceScope {
    User,
    System { user: String, group: Option<String> },
}
#[derive(Tyle)]
enum ServiceType {
    Exec,
    Simple,
    Notify,
    Oneshot,
}
#[derive(Tyle)]
enum Restart {
    No,
    Always,
    OnFailure,
    OnSuccess,
}
#[derive(Tyle)]
enum ServiceArg {
    Text(String),
    Credential(String),
}
#[derive(Tyle)]
enum ProtectSystem {
    No,
    Yes,
    Full,
    Strict,
}

#[derive(Tyle)]
pub(super) struct ServiceOptions<'a> {
    scope: ServiceScope,
    #[tyle(default = None)]
    unit: Option<String>,
    #[tyle(default = None)]
    description: Option<String>,
    #[tyle(default = None)]
    kind: Option<ServiceType>,
    #[tyle(default = None)]
    restart: Option<Restart>,
    #[tyle(default = None)]
    restart_sec: Option<i64>,
    #[tyle(default = [])]
    args: Vec<ServiceArg>,
    #[tyle(default = None)]
    working_directory: Option<String>,
    #[tyle(default = None)]
    environment_file: Option<String>,
    #[tyle(default = [])]
    environment: Vec<EnvVar<'a>>,
    #[tyle(default = [])]
    credentials: Vec<EnvVar<'a>>,
    #[tyle(default = [])]
    after: Vec<String>,
    #[tyle(default = [])]
    wants: Vec<String>,
    #[tyle(default = [])]
    requires: Vec<String>,
    #[tyle(default = [])]
    wanted_by: Vec<String>,
    #[tyle(default = None)]
    memory_max: Option<String>,
    #[tyle(default = None)]
    cpu_quota_percent: Option<i64>,
    #[tyle(default = None)]
    no_new_privileges: Option<bool>,
    #[tyle(default = None)]
    private_tmp: Option<bool>,
    #[tyle(default = None)]
    protect_system: Option<ProtectSystem>,
    #[tyle(default = false)]
    package: bool,
    #[tyle(default = None)]
    visibility: Option<Vec<String>>,
}

#[derive(Tyle, Serialize)]
struct HealthCheck {
    port: i64,
    #[tyle(default = None)]
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[tyle(default = None)]
    #[serde(skip_serializing_if = "Option::is_none")]
    attempts: Option<i64>,
}

#[derive(Tyle)]
pub(super) struct Deployment<'a> {
    binary: Artifact<'a>,
    directory: String,
    #[tyle(default = false)]
    enable: bool,
    #[tyle(default = None)]
    retain: Option<i64>,
    #[tyle(default = None)]
    health_check: Option<HealthCheck>,
    #[tyle(default = [])]
    files: Vec<ArchiveFile<'a>>,
}

#[derive(Tyle)]
pub(super) enum ServiceTarget<'a> {
    Executable(String),
    Deploy(Deployment<'a>),
}

pub(super) fn sdk() -> String {
    declarations!(
        ServiceScope,
        ServiceType,
        Restart,
        ServiceArg,
        ProtectSystem,
        ServiceOptions,
        HealthCheck,
        Deployment,
        ServiceTarget
    )
}

fn literal(s: &str) -> Result<String> {
    ensure!(
        !s.contains(['\r', '\n', '\0']),
        "systemd: expected a single line"
    );
    Ok(s.replace('%', "%%"))
}
fn word(s: &str) -> Result<String> {
    if s == ";" {
        return Ok("\\;".into());
    }
    Ok(format!(
        "\"{}\"",
        literal(s)?.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}
fn absolute(s: &str) -> Result<&str> {
    ensure!(
        s.starts_with('/') && !s.split('/').any(|p| p == ".."),
        "systemd: expected an absolute installation path"
    );
    Ok(s)
}
fn field(lines: &mut Vec<String>, key: &str, s: &str) -> Result<()> {
    ensure!(
        !s.is_empty() && s.trim() == s && !s.ends_with('\\'),
        "systemd: invalid {key}"
    );
    lines.push(format!("{key}={}", literal(s)?));
    Ok(())
}
fn unit(s: &str) -> Result<()> {
    let (base, suffix) = s.rsplit_once('.').context("invalid unit name")?;
    ensure!(
        matches!(
            suffix,
            "service" | "target" | "socket" | "mount" | "timer" | "path" | "slice" | "device"
        ) && s.len() <= 255
            && !base.is_empty()
            && !base.starts_with('@')
            && base.matches('@').count() <= 1
            && base
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-@".contains(&b)),
        "invalid unit name"
    );
    Ok(())
}
fn units(lines: &mut Vec<String>, key: &str, names: &[String]) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    for name in names {
        unit(name)?;
    }
    field(lines, key, &names.join(" "))
}
fn identifier(s: &str, account: bool) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
        && s.bytes()
            .all(|b| b == b'_' || b.is_ascii_alphanumeric() || (account && b == b'-'))
}

impl ServiceOptions<'_> {
    pub(super) fn lower<'a>(
        self,
        name: &'a str,
        target: ServiceTarget<'_>,
        attrs: &mut providers::Attributes,
    ) -> Result<RuleParts<'a>> {
        attrs.visibility = self.visibility;
        let out = self.unit.unwrap_or_else(|| format!("{name}.service"));
        unit(&out)?;
        ensure!(out.ends_with(".service"), "expected .service output");
        let mut lines = vec!["[Unit]".to_owned()];
        if let Some(s) = self.description {
            field(&mut lines, "Description", &s)?;
        }
        units(&mut lines, "After", &self.after)?;
        units(&mut lines, "Wants", &self.wants)?;
        units(&mut lines, "Requires", &self.requires)?;
        lines.extend([String::new(), "[Service]".into()]);
        let kind = match self.kind.unwrap_or(ServiceType::Exec) {
            ServiceType::Exec => "exec",
            ServiceType::Simple => "simple",
            ServiceType::Notify => "notify",
            ServiceType::Oneshot => {
                ensure!(
                    !matches!(target, ServiceTarget::Deploy(_))
                        && !matches!(self.restart, Some(Restart::Always | Restart::OnSuccess)),
                    "invalid oneshot lifecycle"
                );
                "oneshot"
            }
        };
        field(&mut lines, "Type", kind)?;
        let scope = match self.scope {
            ServiceScope::User => "user",
            ServiceScope::System { user, group } => {
                ensure!(
                    identifier(&user, true) && group.as_ref().is_none_or(|g| identifier(g, true)),
                    "invalid systemd account"
                );
                field(&mut lines, "User", &user)?;
                if let Some(g) = group {
                    field(&mut lines, "Group", &g)?;
                }
                "system"
            }
        };
        for (key, value) in [
            ("WorkingDirectory", self.working_directory),
            ("EnvironmentFile", self.environment_file),
        ] {
            if let Some(s) = value {
                field(&mut lines, key, absolute(&s)?)?;
            }
        }
        for (key, value) in environment(name, self.environment)? {
            ensure!(identifier(&key, false), "invalid systemd environment key");
            lines.push(format!("Environment={}", word(&format!("{key}={value}"))?));
        }
        let credentials = environment(name, self.credentials)?;
        for (key, path) in &credentials {
            ensure!(
                key.len() <= 255
                    && !key.starts_with('.')
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
                "invalid credential name"
            );
            field(
                &mut lines,
                "LoadCredential",
                &format!("{key}:{}", absolute(path)?),
            )?;
        }
        let executable = match &target {
            ServiceTarget::Executable(path) => absolute(path)?.to_owned(),
            ServiceTarget::Deploy(d) => format!("{}/current/app", absolute(&d.directory)?),
        };
        let mut command = vec![word(&format!(":{executable}"))?];
        for arg in self.args {
            command.push(match arg {
                ServiceArg::Text(s) => word(&s)?,
                ServiceArg::Credential(key) => {
                    ensure!(
                        credentials.contains_key(&key),
                        "undeclared systemd credential {key}"
                    );
                    format!("\"%d/{key}\"")
                }
            });
        }
        lines.push(format!("ExecStart={}", command.join(" ")));
        if let Some(r) = self.restart {
            field(
                &mut lines,
                "Restart",
                match r {
                    Restart::No => "no",
                    Restart::Always => "always",
                    Restart::OnFailure => "on-failure",
                    Restart::OnSuccess => "on-success",
                },
            )?;
        }
        if let Some(n) = self.restart_sec {
            ensure!(n > 0, "invalid RestartSec");
            lines.push(format!("RestartSec={n}s"));
        }
        if let Some(s) = self.memory_max {
            ensure!(
                s.strip_suffix(['K', 'M', 'G', 'T'])
                    .is_some_and(|n| !n.is_empty()
                        && !n.starts_with('0')
                        && n.bytes().all(|c| c.is_ascii_digit())),
                "invalid MemoryMax"
            );
            field(&mut lines, "MemoryMax", &s)?;
        }
        if let Some(n) = self.cpu_quota_percent {
            ensure!(n > 0, "invalid CPUQuota");
            lines.push(format!("CPUQuota={n}%"));
        }
        for (key, v) in [
            ("NoNewPrivileges", self.no_new_privileges),
            ("PrivateTmp", self.private_tmp),
        ] {
            if let Some(b) = v {
                field(&mut lines, key, if b { "yes" } else { "no" })?;
            }
        }
        if let Some(p) = self.protect_system {
            field(
                &mut lines,
                "ProtectSystem",
                match p {
                    ProtectSystem::No => "no",
                    ProtectSystem::Yes => "yes",
                    ProtectSystem::Full => "full",
                    ProtectSystem::Strict => "strict",
                },
            )?;
        }
        if !self.wanted_by.is_empty() {
            lines.extend([String::new(), "[Install]".into()]);
            units(&mut lines, "WantedBy", &self.wanted_by)?;
        }
        let mut args = vec![lines.join("\n") + "\n"];
        let mut srcs = vec![];
        let mut deps = vec![];
        let tool = if let ServiceTarget::Deploy(mut d) = target {
            ensure!(
                !d.enable || !self.wanted_by.is_empty(),
                "systemd: enable requires wanted_by"
            );
            deps.push(d.binary.label().into_owned());
            d.files.sort_by_key(|f| f.path);
            srcs.extend(d.files.iter().map(|f| f.source.to_owned()));
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct Request<'a> {
                directory: String,
                scope: &'a str,
                enable: bool,
                #[serde(skip_serializing_if = "Option::is_none")]
                health_check: Option<HealthCheck>,
                #[serde(skip_serializing_if = "Option::is_none")]
                retain: Option<i64>,
                paths: Vec<&'a str>,
            }
            args.push(serde_json::to_string(&Request {
                directory: d.directory,
                scope,
                enable: d.enable,
                health_check: d.health_check,
                retain: d.retain,
                paths: d.files.iter().map(|f| f.path).collect(),
            })?);
            deploy::TOOL
        } else {
            "anvix:write-file"
        };
        Ok((
            name,
            srcs,
            deps,
            Kind::Genrule {
                tool: tool.into(),
                args: args.into(),
                out: out.into(),
                package: self.package,
                publish: vec![],
                env: Default::default(),
            },
        ))
    }
}
