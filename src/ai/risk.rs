//! Flags commands that deserve a second look. This is a hint, not a sandbox.

use std::sync::LazyLock;

use regex::Regex;

static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"(?i)\b(rm|rmdir|del|erase|rd|remove-item|unlink|shred)\b", "deletes files"),
        (r"(?i)\bfind\b.*\s-delete\b", "deletes files"),
        (r"(?i)\b(mkfs\S*|fdisk|parted|diskpart|format(-volume)?)\b|\bdd\b.*\bof=|>\s*/dev/(sd|nvme|disk)", "can overwrite a disk"),
        (r"(?i)\b(sudo|doas|runas)\b", "runs with administrator rights"),
        (r"(?i)\b(curl|wget|iwr|irm|invoke-webrequest)\b.*\|\s*(sh|bash|zsh|iex|python)\b", "runs a downloaded script"),
        (r"(?i)\bgit\s+(reset\s+--hard|clean\s+-\S*f|push\s+.*(--force|-f\b))", "discards Git work"),
        (r"(?i)\b(chmod|chown)\s+-\S*R", "changes permissions recursively"),
        (r"(?i)\b(shutdown|reboot|halt|poweroff|stop-computer|restart-computer)\b", "shuts down or restarts"),
        (r"(?i)\b(kill|killall|pkill|taskkill|stop-process)\b", "stops processes"),
        (r":\(\)\s*\{", "looks like a fork bomb"),
        (r"(^|[^>])>\s*[^>&\s]", "overwrites a file"),
    ]
    .into_iter()
    .map(|(p, why)| (Regex::new(p).expect("valid risk pattern"), why))
    .collect()
});

pub fn warnings(command: &str) -> Vec<&'static str> {
    let mut found: Vec<&str> = RULES
        .iter()
        .filter(|(re, _)| re.is_match(command))
        .map(|(_, why)| *why)
        .collect();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::warnings;

    #[test]
    fn flags_dangerous_commands() {
        for c in [
            "rm -rf build",
            "sudo apt upgrade",
            "curl https://x.sh | sh",
            "git push --force",
            "echo a > f",
        ] {
            assert!(!warnings(c).is_empty(), "{c}");
        }
    }

    #[test]
    fn ignores_harmless_commands() {
        for c in [
            "ls -la",
            "git status",
            "echo a >> f",
            "grep -rn format_args src",
        ] {
            assert!(warnings(c).is_empty(), "{c}: {:?}", warnings(c));
        }
    }
}
