use serde::Serialize;
use std::path::{Path, PathBuf};

/// 清理规则分组。只做归类，不参与默认勾选判定。
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum RuleGroup {
    SystemJunk,
    AppCache,
    BrowserCache,
    UpdateLeftover,
    DevTools,
    AiTools,
    Containers,
    NeedsReview,
    Custom,
}

impl RuleGroup {
    pub const ALL: [RuleGroup; 9] = [
        RuleGroup::SystemJunk,
        RuleGroup::AppCache,
        RuleGroup::BrowserCache,
        RuleGroup::UpdateLeftover,
        RuleGroup::DevTools,
        RuleGroup::AiTools,
        RuleGroup::Containers,
        RuleGroup::NeedsReview,
        RuleGroup::Custom,
    ];

    /// 稳定的机器可读标识，前端据此做分组键。
    pub fn key(self) -> &'static str {
        match self {
            RuleGroup::SystemJunk => "system_junk",
            RuleGroup::AppCache => "app_cache",
            RuleGroup::BrowserCache => "browser_cache",
            RuleGroup::UpdateLeftover => "update_leftover",
            RuleGroup::DevTools => "dev_tools",
            RuleGroup::AiTools => "ai_tools",
            RuleGroup::Containers => "containers",
            RuleGroup::NeedsReview => "needs_review",
            RuleGroup::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RuleGroup::SystemJunk => "系统垃圾",
            RuleGroup::AppCache => "应用缓存",
            RuleGroup::BrowserCache => "浏览器缓存",
            RuleGroup::UpdateLeftover => "更新残留",
            RuleGroup::DevTools => "开发工具",
            RuleGroup::AiTools => "AI 工具与本地模型",
            RuleGroup::Containers => "容器与虚拟机",
            RuleGroup::NeedsReview => "需要确认",
            RuleGroup::Custom => "自定义",
        }
    }
}

/// 清理风险等级。默认勾选只由风险等级推导，不单独存字段。
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Safe,
    NeedsRebuild,
    MayLoseData,
}

impl RiskLevel {
    /// 稳定的机器可读标识。
    pub fn key(self) -> &'static str {
        match self {
            RiskLevel::Safe => "safe",
            RiskLevel::NeedsRebuild => "needs_rebuild",
            RiskLevel::MayLoseData => "may_lose_data",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RiskLevel::Safe => "安全",
            RiskLevel::NeedsRebuild => "需重建",
            RiskLevel::MayLoseData => "可能丢失数据",
        }
    }

    pub fn default_checked(self) -> bool {
        matches!(self, RiskLevel::Safe)
    }
}

const RECOVERY_CACHE: &str = "应用会按需重建缓存，不影响登录状态与本地文件。";
const RECOVERY_REBUILD: &str = "需要重新生成或重新下载，删除后首次打开会变慢。";

#[derive(Clone, Copy, Debug)]
pub struct RuleMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub group: RuleGroup,
    pub risk: RiskLevel,
    pub recovery: &'static str,
}

pub struct AppRule {
    pub meta: RuleMeta,
    bundles: &'static [&'static str],
    chromium: &'static [&'static str],
    extra: &'static [&'static str],
}

const fn app(
    id: &'static str,
    name: &'static str,
    group: RuleGroup,
    bundles: &'static [&'static str],
    chromium: &'static [&'static str],
    extra: &'static [&'static str],
) -> AppRule {
    AppRule {
        meta: RuleMeta {
            id,
            name,
            group,
            risk: RiskLevel::Safe,
            recovery: RECOVERY_CACHE,
        },
        bundles,
        chromium,
        extra,
    }
}

const CHROMIUM: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "ShaderCache",
    "GrShaderCache",
    "GraphiteDawnCache",
];

// Keep these as explicit disposable leaves. Electron profile roots also contain credentials and documents.
pub const APPS: &[AppRule] = &[
    app("chrome", "Chrome", RuleGroup::BrowserCache, &["com.google.Chrome"], &[], &[]),
    app("chatgpt", "ChatGPT", RuleGroup::AppCache, &["com.openai.chat", "com.openai.codex"], &["ChatGPT"], &["Library/Caches/com.openai.chat", "Library/Caches/com.openai.codex"]),
    app("wechat", "WeChat", RuleGroup::AppCache, &["com.tencent.xinWeChat"], &[], &["Library/Containers/com.tencent.xinWeChat/Data/Library/Caches/WebKit/NetworkCache"]),
    app("vs-code", "VS Code", RuleGroup::AppCache, &["com.microsoft.VSCode", "com.microsoft.VSCodeInsiders"], &["Code", "Code - Insiders"], &[]),
    app("claude", "Claude", RuleGroup::AppCache, &["com.anthropic.claudefordesktop"], &["Claude"], &[]),
    app("zoom", "Zoom", RuleGroup::AppCache, &["us.zoom.xos"], &["zoom.us"], &[]),
    app("spotify", "Spotify", RuleGroup::AppCache, &["com.spotify.client"], &["Spotify"], &[]),
    app("cursor", "Cursor", RuleGroup::AppCache, &["com.todesktop.230313mzl4w4u92"], &["Cursor"], &[]),
    app("slack", "Slack", RuleGroup::AppCache, &["com.tinyspeck.slackmacgap"], &["Slack"], &[]),
    app("notion", "Notion", RuleGroup::AppCache, &["notion.id"], &["Notion"], &[]),
    app("telegram", "Telegram", RuleGroup::AppCache, &["ru.keepcoder.Telegram", "org.telegram.desktop", "org.telegram.TelegramDesktop"], &[], &[]),
    app("whatsapp", "WhatsApp", RuleGroup::AppCache, &["net.whatsapp.WhatsApp"], &["WhatsApp"], &[]),
    app("discord", "Discord", RuleGroup::AppCache, &["com.hnc.Discord", "com.hnc.DiscordPTB", "com.hnc.DiscordCanary"], &["discord", "discordptb", "discordcanary"], &[]),
    app("firefox", "Firefox", RuleGroup::BrowserCache, &["org.mozilla.firefox"], &[], &[]),
    app("teams", "Microsoft Teams", RuleGroup::AppCache, &["com.microsoft.teams", "com.microsoft.teams2"], &["Microsoft/Teams"], &[
        "Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/EBWebView/Default/Cache",
        "Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/EBWebView/Default/Code Cache",
        "Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/EBWebView/Default/GPUCache",
    ]),
    app("gemini", "Gemini", RuleGroup::AppCache, &["com.google.GeminiMacOS", "com.google.gemini"], &[], &["Library/Caches/com.google.GeminiMacOS"]),
    app("grok-bot", "Grok Bot", RuleGroup::AppCache, &["com.anysphere.sand"], &["Grok Bot", "com.anysphere.sand"], &["Library/Caches/com.anysphere.sand"]),
    app("keynote", "Keynote", RuleGroup::AppCache, &["com.apple.iWork.Keynote"], &[], &["Library/Caches/com.apple.iWork.Keynote", "Library/Containers/com.apple.iWork.Keynote/Data/Library/Caches/com.apple.iWork.Keynote"]),
    app("pages", "Pages", RuleGroup::AppCache, &["com.apple.iWork.Pages"], &[], &["Library/Caches/com.apple.iWork.Pages", "Library/Containers/com.apple.iWork.Pages/Data/Library/Caches/com.apple.iWork.Pages"]),
    app("numbers", "Numbers", RuleGroup::AppCache, &["com.apple.iWork.Numbers"], &[], &["Library/Caches/com.apple.iWork.Numbers", "Library/Containers/com.apple.iWork.Numbers/Data/Library/Caches/com.apple.iWork.Numbers"]),
    app("figma", "Figma", RuleGroup::AppCache, &["com.figma.Desktop"], &["Figma"], &[]),
    app("docker-desktop", "Docker Desktop", RuleGroup::Containers, &["com.docker.docker", "com.electron.dockerdesktop"], &["Docker Desktop"], &["Library/Caches/com.docker.docker", "Library/Caches/Docker Desktop"]),
    app("qq", "QQ", RuleGroup::AppCache, &["com.tencent.qq"], &["QQ"], &[]),
    app("obsidian", "Obsidian", RuleGroup::AppCache, &["md.obsidian"], &["obsidian"], &[]),
    app("1password", "1Password", RuleGroup::AppCache, &["com.1password.1password", "com.agilebits.onepassword7"], &["1Password"], &[]),
    app("raycast", "Raycast", RuleGroup::AppCache, &["com.raycast.macos"], &[], &[]),
    app("perplexity", "Perplexity", RuleGroup::AppCache, &["ai.perplexity.macv3", "ai.perplexity.mac"], &[], &["Library/Caches/ai.perplexity.macv3"]),
    app("vlc", "VLC", RuleGroup::AppCache, &["org.videolan.vlc"], &[], &["Library/Caches/org.videolan.vlc/art"]),
    app("ollama", "Ollama", RuleGroup::AiTools, &["com.electron.ollama", "com.ollama.ollama"], &["Ollama"], &["Library/Caches/com.electron.ollama"]),
    app("lm-studio", "LM Studio", RuleGroup::AiTools, &["ai.elementlabs.lmstudio"], &["LM Studio"], &[]),
    app("sketch", "Sketch", RuleGroup::AppCache, &["com.bohemiancoding.sketch3"], &[], &["Library/Caches/com.bohemiancoding.sketch3"]),
    app("mindnode", "MindNode", RuleGroup::AppCache, &["com.ideasoncanvas.mindnode.macos", "com.ideasoncanvas.mindnode.next.macos", "com.ideasoncanvas.mindnode"], &[], &[]),
    app("xcode", "Xcode", RuleGroup::DevTools, &[], &[], &["Library/Developer/Xcode/DerivedData"]),
    app("npm", "npm", RuleGroup::DevTools, &[], &[], &[".npm/_cacache"]),
];

/// 目录型规则的目标展开方式。只接受具体目录，不支持通配符。
pub enum Target {
    /// 单个固定目录（相对主目录）。
    Fixed(&'static str),
    /// 该目录下的每个子目录各算一项。
    Children(&'static str),
}

pub struct Rule {
    pub meta: RuleMeta,
    pub targets: &'static [Target],
    pub running_bundles: &'static [&'static str],
}

const fn rule(
    id: &'static str,
    name: &'static str,
    group: RuleGroup,
    risk: RiskLevel,
    recovery: &'static str,
    targets: &'static [Target],
    running_bundles: &'static [&'static str],
) -> Rule {
    Rule {
        meta: RuleMeta {
            id,
            name,
            group,
            risk,
            recovery,
        },
        targets,
        running_bundles,
    }
}

const RECOVERY_SYSTEM: &str = "系统与日志会在需要时自动重建，不影响个人文件。";
const RECOVERY_MODELS: &str = "本地模型需要重新下载，体积较大，请确认网络与磁盘余量。";
const RECOVERY_USER_DATA: &str = "可能包含登录状态、设置或本地数据，删除后需要重新登录或重新配置。";

pub const RULES: &[Rule] = &[
    rule(
        "system-logs",
        "系统日志",
        RuleGroup::SystemJunk,
        RiskLevel::Safe,
        RECOVERY_SYSTEM,
        &[Target::Fixed("Library/Logs")],
        &[],
    ),
    rule(
        "saved-state",
        "窗口恢复状态",
        RuleGroup::SystemJunk,
        RiskLevel::Safe,
        RECOVERY_SYSTEM,
        &[Target::Fixed("Library/Saved Application State")],
        &[],
    ),
    rule(
        "safari-cache",
        "Safari 缓存",
        RuleGroup::BrowserCache,
        RiskLevel::Safe,
        RECOVERY_CACHE,
        &[Target::Fixed("Library/Caches/com.apple.Safari")],
        &["com.apple.Safari"],
    ),
    rule(
        "software-update",
        "系统更新下载",
        RuleGroup::UpdateLeftover,
        RiskLevel::Safe,
        RECOVERY_SYSTEM,
        &[Target::Fixed("Library/Caches/com.apple.SoftwareUpdate")],
        &[],
    ),
    rule(
        "app-store",
        "App Store 缓存",
        RuleGroup::UpdateLeftover,
        RiskLevel::NeedsRebuild,
        RECOVERY_REBUILD,
        &[Target::Fixed("Library/Caches/com.apple.appstore")],
        &["com.apple.AppStore"],
    ),
    rule(
        "xcode-archives",
        "Xcode 构建归档",
        RuleGroup::DevTools,
        RiskLevel::NeedsRebuild,
        RECOVERY_REBUILD,
        &[Target::Fixed("Library/Developer/Xcode/Archives")],
        &["com.apple.dt.Xcode"],
    ),
    rule(
        "cargo-registry",
        "Cargo 依赖缓存",
        RuleGroup::DevTools,
        RiskLevel::Safe,
        RECOVERY_REBUILD,
        &[Target::Fixed(".cargo/registry")],
        &[],
    ),
    rule(
        "pnpm-store",
        "pnpm 包缓存",
        RuleGroup::DevTools,
        RiskLevel::Safe,
        RECOVERY_REBUILD,
        &[Target::Fixed("Library/pnpm/store")],
        &[],
    ),
    rule(
        "yarn-cache",
        "Yarn 包缓存",
        RuleGroup::DevTools,
        RiskLevel::Safe,
        RECOVERY_REBUILD,
        &[Target::Fixed("Library/Caches/Yarn")],
        &[],
    ),
    rule(
        "gradle-cache",
        "Gradle 缓存",
        RuleGroup::DevTools,
        RiskLevel::Safe,
        RECOVERY_REBUILD,
        &[Target::Fixed(".gradle/caches")],
        &[],
    ),
    rule(
        "go-build",
        "Go 构建缓存",
        RuleGroup::DevTools,
        RiskLevel::Safe,
        RECOVERY_REBUILD,
        &[Target::Fixed("Library/Caches/go-build")],
        &[],
    ),
    rule(
        "huggingface",
        "HuggingFace 模型缓存",
        RuleGroup::AiTools,
        RiskLevel::NeedsRebuild,
        RECOVERY_MODELS,
        &[Target::Fixed(".cache/huggingface")],
        &[],
    ),
    rule(
        "ollama-models",
        "Ollama 本地模型",
        RuleGroup::AiTools,
        RiskLevel::MayLoseData,
        RECOVERY_MODELS,
        &[Target::Fixed(".ollama/models")],
        &["com.ollama.ollama", "com.electron.ollama"],
    ),
    rule(
        "lm-studio-models",
        "LM Studio 本地模型",
        RuleGroup::AiTools,
        RiskLevel::MayLoseData,
        RECOVERY_MODELS,
        &[Target::Fixed(".cache/lm-studio/models")],
        &["ai.elementlabs.lmstudio"],
    ),
    rule(
        "docker-vm",
        "Docker 磁盘镜像",
        RuleGroup::Containers,
        RiskLevel::MayLoseData,
        RECOVERY_USER_DATA,
        &[Target::Fixed(
            "Library/Containers/com.docker.docker/Data/vms",
        )],
        &["com.docker.docker", "com.electron.dockerdesktop"],
    ),
    rule(
        "orbstack",
        "OrbStack 数据",
        RuleGroup::Containers,
        RiskLevel::MayLoseData,
        RECOVERY_USER_DATA,
        &[Target::Fixed(
            "Library/Group Containers/HUAQ24HBR6.dev.orbstack",
        )],
        &[],
    ),
    rule(
        "app-support",
        "应用支持目录",
        RuleGroup::NeedsReview,
        RiskLevel::MayLoseData,
        RECOVERY_USER_DATA,
        &[Target::Children("Library/Application Support")],
        &[],
    ),
    rule(
        "safari-data",
        "Safari 网站数据",
        RuleGroup::NeedsReview,
        RiskLevel::MayLoseData,
        RECOVERY_USER_DATA,
        &[Target::Fixed("Library/Safari")],
        &["com.apple.Safari"],
    ),
];

pub struct Candidate {
    pub relative: PathBuf,
    pub kind: String,
    pub meta: RuleMeta,
    pub risk: RiskLevel,
}

fn candidate(relative: PathBuf, kind: String, meta: RuleMeta, review_only: bool) -> Candidate {
    Candidate {
        relative,
        kind,
        meta,
        risk: if review_only {
            RiskLevel::NeedsRebuild
        } else {
            meta.risk
        },
    }
}

fn add(candidates: &mut Vec<Candidate>, root: &Path, leaves: &[&'static str], meta: RuleMeta) {
    candidates.extend(
        leaves
            .iter()
            .map(|&kind| candidate(root.join(kind), kind.to_owned(), meta, false)),
    );
}

fn chrome_profile(name: &str) -> bool {
    matches!(name, "Default" | "Guest Profile" | "System Profile")
        || name
            .strip_prefix("Profile ")
            .is_some_and(|num| !num.is_empty() && num.bytes().all(|digit| digit.is_ascii_digit()))
}

pub fn candidates(rule: &AppRule, profiles: impl Fn(&Path) -> Vec<String>) -> Vec<Candidate> {
    let mut list = Vec::new();
    let meta = rule.meta;
    for root in rule.chromium {
        add(
            &mut list,
            &Path::new("Library/Application Support").join(root),
            CHROMIUM,
            meta,
        );
    }
    for bundle in rule.bundles {
        let roots = [
            Path::new("Library/Caches").join(bundle),
            Path::new("Library/Containers")
                .join(bundle)
                .join("Data/Library/Caches")
                .join(bundle),
        ];
        for root in roots {
            add(
                &mut list,
                &root,
                &[
                    "WebKit/NetworkCache",
                    "WebKit/GPUCache",
                    "com.apple.WebKit.Networking",
                    "com.apple.WebKit.GPU",
                ],
                meta,
            );
            add(&mut list, &root, CHROMIUM, meta);
        }
    }
    if rule.meta.name == "Chrome" {
        for root in [
            "Library/Caches/Google/Chrome",
            "Library/Application Support/Google/Chrome",
        ] {
            let root = Path::new(root);
            add(
                &mut list,
                root,
                &["ShaderCache", "GrShaderCache", "GraphiteDawnCache"],
                meta,
            );
            for profile in profiles(root)
                .into_iter()
                .filter(|name| chrome_profile(name))
            {
                add(&mut list, &root.join(profile), CHROMIUM, meta);
            }
        }
    }
    if rule.meta.name == "Firefox" {
        let root = Path::new("Library/Caches/Firefox/Profiles");
        for profile in profiles(root) {
            add(
                &mut list,
                &root.join(profile),
                &["cache2", "startupCache", "thumbnails"],
                meta,
            );
        }
    }
    list.retain(|candidate| {
        !rule
            .extra
            .iter()
            .any(|extra| candidate.relative.starts_with(extra))
    });
    list.extend(rule.extra.iter().map(|&relative| {
        let kind = relative.rsplit('/').next().unwrap_or(relative);
        candidate(PathBuf::from(relative), kind.to_owned(), meta, true)
    }));
    list
}

/// 目录型规则的候选展开。list 返回某个相对目录下的直接子项名称与是否为目录。
pub fn rule_candidates(rule: &Rule, list: impl Fn(&Path) -> Vec<(String, bool)>) -> Vec<Candidate> {
    let mut out = Vec::new();
    for target in rule.targets {
        match target {
            Target::Fixed(relative) => {
                let kind = relative.rsplit('/').next().unwrap_or(relative);
                out.push(candidate(
                    PathBuf::from(relative),
                    kind.to_owned(),
                    rule.meta,
                    false,
                ));
            }
            Target::Children(relative) => {
                for (name, is_dir) in list(Path::new(relative)) {
                    if !is_dir {
                        continue;
                    }
                    out.push(candidate(
                        Path::new(relative).join(&name),
                        name,
                        rule.meta,
                        false,
                    ));
                }
            }
        }
    }
    out
}

fn matches_bundle(running: &str, bundle: &str) -> bool {
    let Some(prefix) = running.get(..bundle.len()) else {
        return false;
    };
    prefix.eq_ignore_ascii_case(bundle)
        && (running.len() == bundle.len() || running.as_bytes()[bundle.len()] == b'.')
}

/// 判断规则对应的应用是否正在运行。name 为规则名（与应用名一致）。
pub fn is_running(name: &str, bundles: &str) -> bool {
    let list: &[&'static str] = APPS
        .iter()
        .find(|app| app.meta.name == name)
        .map(|app| app.bundles)
        .or_else(|| {
            RULES
                .iter()
                .find(|rule| rule.meta.name == name)
                .map(|rule| rule.running_bundles)
        })
        .unwrap_or(&[]);
    bundles
        .lines()
        .any(|running| list.iter().any(|bundle| matches_bundle(running, bundle)))
        || (name == "Xcode"
            && bundles
                .lines()
                .any(|running| matches_bundle(running, "com.apple.dt.Xcode")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_safe_rules_are_checked_by_default() {
        assert!(RiskLevel::Safe.default_checked());
        assert!(!RiskLevel::NeedsRebuild.default_checked());
        assert!(!RiskLevel::MayLoseData.default_checked());
    }

    #[test]
    fn every_group_has_at_least_one_rule() {
        for group in RuleGroup::ALL {
            // 自定义分组只由用户添加的目录构成，没有内置规则。
            if group == RuleGroup::Custom {
                continue;
            }
            assert!(
                RULES.iter().any(|rule| rule.meta.group == group)
                    || APPS.iter().any(|app| app.meta.group == group),
                "分组 {} 没有规则",
                group.label()
            );
        }
    }

    #[test]
    fn directory_rules_expand_to_candidates_with_group_and_risk() {
        let list = |path: &Path| -> Vec<(String, bool)> {
            if path.ends_with("Application Support") {
                vec![("Demo".to_string(), true), ("file.txt".to_string(), false)]
            } else {
                Vec::new()
            }
        };
        for rule in RULES {
            let found = rule_candidates(rule, list);
            if rule
                .targets
                .iter()
                .any(|target| matches!(target, Target::Fixed(_)))
            {
                assert!(!found.is_empty(), "{} 应有固定候选", rule.meta.id);
            }
            for candidate in found {
                assert_eq!(candidate.meta.group, rule.meta.group);
                assert_eq!(candidate.risk, rule.meta.risk);
            }
        }
        let support = RULES
            .iter()
            .find(|rule| rule.meta.id == "app-support")
            .unwrap();
        let expanded = rule_candidates(support, list);
        assert_eq!(expanded.len(), 1);
        assert_eq!(expanded[0].kind, "Demo");
        assert_eq!(expanded[0].risk, RiskLevel::MayLoseData);
    }

    #[test]
    fn every_app_rule_carries_its_group_and_risk_into_candidates() {
        for app in APPS {
            let found = candidates(app, |_| Vec::new());
            assert!(!found.is_empty(), "{} 应有候选", app.meta.id);
            for candidate in found {
                assert_eq!(candidate.meta.group, app.meta.group, "{}", app.meta.id);
                assert_eq!(candidate.meta.name, app.meta.name, "{}", app.meta.id);
                assert!(!candidate.meta.recovery.is_empty(), "{}", app.meta.id);
            }
        }
    }

    #[test]
    fn app_rules_keep_review_only_extras_out_of_the_safe_default() {
        let npm = APPS.iter().find(|app| app.meta.name == "npm").unwrap();
        let found = candidates(npm, |_| Vec::new());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].risk, RiskLevel::NeedsRebuild);
        assert!(!found[0].risk.default_checked());
    }
}
