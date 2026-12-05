use std::path::{Path, PathBuf};

pub struct AppRule {
    pub name: &'static str,
    bundles: &'static [&'static str],
    chromium: &'static [&'static str],
    extra: &'static [&'static str],
}

const fn app(
    name: &'static str,
    bundles: &'static [&'static str],
    chromium: &'static [&'static str],
    extra: &'static [&'static str],
) -> AppRule {
    AppRule {
        name,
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
    app("Chrome", &["com.google.Chrome"], &[], &[]),
    app("ChatGPT", &["com.openai.chat", "com.openai.codex"], &["ChatGPT"], &["Library/Caches/com.openai.chat", "Library/Caches/com.openai.codex"]),
    app("WeChat", &["com.tencent.xinWeChat"], &[], &["Library/Containers/com.tencent.xinWeChat/Data/Library/Caches/WebKit/NetworkCache"]),
    app("VS Code", &["com.microsoft.VSCode", "com.microsoft.VSCodeInsiders"], &["Code", "Code - Insiders"], &[]),
    app("Claude", &["com.anthropic.claudefordesktop"], &["Claude"], &[]),
    app("Zoom", &["us.zoom.xos"], &["zoom.us"], &[]),
    app("Spotify", &["com.spotify.client"], &["Spotify"], &[]),
    app("Cursor", &["com.todesktop.230313mzl4w4u92"], &["Cursor"], &[]),
    app("Slack", &["com.tinyspeck.slackmacgap"], &["Slack"], &[]),
    app("Notion", &["notion.id"], &["Notion"], &[]),
    app("Telegram", &["ru.keepcoder.Telegram", "org.telegram.desktop", "org.telegram.TelegramDesktop"], &[], &[]),
    app("WhatsApp", &["net.whatsapp.WhatsApp"], &["WhatsApp"], &[]),
    app("Discord", &["com.hnc.Discord", "com.hnc.DiscordPTB", "com.hnc.DiscordCanary"], &["discord", "discordptb", "discordcanary"], &[]),
    app("Firefox", &["org.mozilla.firefox"], &[], &[]),
    app("Microsoft Teams", &["com.microsoft.teams", "com.microsoft.teams2"], &["Microsoft/Teams"], &[
        "Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/EBWebView/Default/Cache",
        "Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/EBWebView/Default/Code Cache",
        "Library/Containers/com.microsoft.teams2/Data/Library/Application Support/Microsoft/MSTeams/EBWebView/Default/GPUCache",
    ]),
    app("Gemini", &["com.google.GeminiMacOS", "com.google.gemini"], &[], &["Library/Caches/com.google.GeminiMacOS"]),
    app("Grok Bot", &["com.anysphere.sand"], &["Grok Bot", "com.anysphere.sand"], &["Library/Caches/com.anysphere.sand"]),
    app("Keynote", &["com.apple.iWork.Keynote"], &[], &["Library/Caches/com.apple.iWork.Keynote", "Library/Containers/com.apple.iWork.Keynote/Data/Library/Caches/com.apple.iWork.Keynote"]),
    app("Pages", &["com.apple.iWork.Pages"], &[], &["Library/Caches/com.apple.iWork.Pages", "Library/Containers/com.apple.iWork.Pages/Data/Library/Caches/com.apple.iWork.Pages"]),
    app("Numbers", &["com.apple.iWork.Numbers"], &[], &["Library/Caches/com.apple.iWork.Numbers", "Library/Containers/com.apple.iWork.Numbers/Data/Library/Caches/com.apple.iWork.Numbers"]),
    app("Figma", &["com.figma.Desktop"], &["Figma"], &[]),
    app("Docker Desktop", &["com.docker.docker", "com.electron.dockerdesktop"], &["Docker Desktop"], &["Library/Caches/com.docker.docker", "Library/Caches/Docker Desktop"]),
    app("QQ", &["com.tencent.qq"], &["QQ"], &[]),
    app("Obsidian", &["md.obsidian"], &["obsidian"], &[]),
    app("1Password", &["com.1password.1password", "com.agilebits.onepassword7"], &["1Password"], &[]),
    app("Raycast", &["com.raycast.macos"], &[], &[]),
    app("Perplexity", &["ai.perplexity.macv3", "ai.perplexity.mac"], &[], &["Library/Caches/ai.perplexity.macv3"]),
    app("VLC", &["org.videolan.vlc"], &[], &["Library/Caches/org.videolan.vlc/art"]),
    app("Ollama", &["com.electron.ollama", "com.ollama.ollama"], &["Ollama"], &["Library/Caches/com.electron.ollama"]),
    app("LM Studio", &["ai.elementlabs.lmstudio"], &["LM Studio"], &[]),
    app("Sketch", &["com.bohemiancoding.sketch3"], &[], &["Library/Caches/com.bohemiancoding.sketch3"]),
    app("MindNode", &["com.ideasoncanvas.mindnode.macos", "com.ideasoncanvas.mindnode.next.macos", "com.ideasoncanvas.mindnode"], &[], &[]),
    app("Xcode", &[], &[], &["Library/Developer/Xcode/DerivedData"]),
    app("npm", &[], &[], &[".npm/_cacache"]),
];

pub struct Candidate {
    pub relative: PathBuf,
    pub kind: &'static str,
    pub review_only: bool,
}

fn add(candidates: &mut Vec<Candidate>, root: &Path, leaves: &[&'static str]) {
    candidates.extend(leaves.iter().map(|&kind| Candidate {
        relative: root.join(kind),
        kind,
        review_only: false,
    }));
}

fn chrome_profile(name: &str) -> bool {
    matches!(name, "Default" | "Guest Profile" | "System Profile")
        || name
            .strip_prefix("Profile ")
            .is_some_and(|num| !num.is_empty() && num.bytes().all(|digit| digit.is_ascii_digit()))
}

pub fn candidates(rule: &AppRule, profiles: impl Fn(&Path) -> Vec<String>) -> Vec<Candidate> {
    let mut list = Vec::new();
    for root in rule.chromium {
        add(
            &mut list,
            &Path::new("Library/Application Support").join(root),
            CHROMIUM,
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
            );
            add(&mut list, &root, CHROMIUM);
        }
    }
    if rule.name == "Chrome" {
        for root in [
            "Library/Caches/Google/Chrome",
            "Library/Application Support/Google/Chrome",
        ] {
            let root = Path::new(root);
            add(
                &mut list,
                root,
                &["ShaderCache", "GrShaderCache", "GraphiteDawnCache"],
            );
            for profile in profiles(root)
                .into_iter()
                .filter(|name| chrome_profile(name))
            {
                add(&mut list, &root.join(profile), CHROMIUM);
            }
        }
    }
    if rule.name == "Firefox" {
        let root = Path::new("Library/Caches/Firefox/Profiles");
        for profile in profiles(root) {
            add(
                &mut list,
                &root.join(profile),
                &["cache2", "startupCache", "thumbnails"],
            );
        }
    }
    list.retain(|candidate| {
        !rule
            .extra
            .iter()
            .any(|extra| candidate.relative.starts_with(extra))
    });
    list.extend(rule.extra.iter().map(|&relative| Candidate {
        relative: PathBuf::from(relative),
        kind: relative.rsplit('/').next().unwrap_or(relative),
        review_only: true,
    }));
    list
}

pub fn is_running(app: &str, bundles: &str) -> bool {
    let Some(rule) = APPS.iter().find(|rule| rule.name == app) else {
        return false;
    };
    bundles.lines().any(|running| {
        let matches_bundle = |bundle: &str| {
            let Some(prefix) = running.get(..bundle.len()) else {
                return false;
            };
            prefix.eq_ignore_ascii_case(bundle)
                && (running.len() == bundle.len() || running.as_bytes()[bundle.len()] == b'.')
        };
        rule.bundles.iter().any(|bundle| matches_bundle(bundle))
            || (app == "Xcode" && matches_bundle("com.apple.dt.Xcode"))
    })
}
