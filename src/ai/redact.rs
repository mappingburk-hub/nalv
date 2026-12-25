//! Best-effort removal of secrets before text leaves the machine.

use std::sync::LazyLock;

use regex::Regex;

const MASK: &str = "[REDACTED]";

static RULES: LazyLock<Vec<(Regex, String)>> = LazyLock::new(|| {
    let rule = |pattern: &str, replacement: String| {
        (
            Regex::new(pattern).expect("valid redaction pattern"),
            replacement,
        )
    };
    vec![
        // Private key blocks, including ones cut off before the END line.
        rule(
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(-----END [A-Z ]*PRIVATE KEY-----|\z)",
            MASK.into(),
        ),
        // The end of a key whose BEGIN line is out of view.
        rule(r"(?s)\A.*?-----END [A-Z ]*PRIVATE KEY-----", MASK.into()),
        // Well-known token formats.
        rule(
            r"\b(sk-[A-Za-z0-9_\-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_\-]{16,}|xox[abprs]-[A-Za-z0-9\-]{10,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_\-]{30,})",
            MASK.into(),
        ),
        // JSON Web Tokens.
        rule(
            r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
            MASK.into(),
        ),
        // Authorization headers.
        rule(
            r"(?i)\b(authorization\s*:\s*(?:bearer|basic|token)?\s*|bearer\s+)[A-Za-z0-9._~+/=\-]{8,}",
            format!("${{1}}{MASK}"),
        ),
        // Credentials inside URLs, including tokens without a colon.
        rule(
            r"([a-zA-Z][a-zA-Z0-9+.\-]*://)[^/\s]+@",
            format!("${{1}}{MASK}@"),
        ),
        // NAME=value and name: value assignments with a sensitive name.
        rule(
            r#"(?i)([A-Za-z0-9_\-]*(?:password|passwd|[_\-]pass|pwd|secret|token|cookie|api[_\-]?key|access[_\-]?key|private[_\-]?key)[A-Za-z0-9_\-]*["']?\s*[=:]\s*)("[^"\n]*"|'[^'\n]*'|[^\s"']+)"#,
            format!("${{1}}{MASK}"),
        ),
        // --password value style flags.
        rule(
            r#"(?i)(--(?:password|token|secret|api-key)[ =])("[^"\n]*"|'[^'\n]*'|\S+)"#,
            format!("${{1}}{MASK}"),
        ),
        // curl -u name:password
        rule(
            r#"((?:^|\s)(?:-u|--user)[ =]?["']?[^\s:"']+:)[^\s"']+"#,
            format!("${{1}}{MASK}"),
        ),
    ]
});

pub fn redact(text: &str) -> String {
    RULES.iter().fold(text.to_owned(), |acc, (re, with)| {
        re.replace_all(&acc, with.as_str()).into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn hides_common_secrets() {
        for (input, secret) in [
            ("export API_KEY=abc123def", "abc123def"),
            ("DB_PASSWORD: 'hunter2 long'", "hunter2"),
            (r#"{"client_secret": "s3cr3tvalue"}"#, "s3cr3tvalue"),
            (
                "curl -H 'Authorization: Bearer abcdefgh12345678'",
                "abcdefgh12345678",
            ),
            (
                "git clone https://me:p4ssw0rd@example.com/r.git",
                "p4ssw0rd",
            ),
            ("token ghp_abcdefghijklmnopqrstuvwxyz0123", "ghp_abc"),
            ("mysql --password hunter2", "hunter2"),
            ("mysql --password 'correct horse'", "horse"),
            ("postgres://admin:p@ssw0rd@db/x", "ssw0rd"),
            ("https://abc123token@github.com/r", "abc123token"),
            ("curl -u admin:hunter2 http://x", "hunter2"),
            ("MYSQL_PWD=hunter2", "hunter2"),
            ("DB_PASS=hunter2", "hunter2"),
            ("Set-Cookie: session=deadbeef", "deadbeef"),
            ("MIIEowIBAAK\n-----END RSA PRIVATE KEY-----", "MIIEow"),
            ("-----BEGIN RSA PRIVATE KEY-----\nMIIEow\n", "MIIEow"),
        ] {
            let out = redact(input);
            assert!(!out.contains(secret), "{input} -> {out}");
        }
    }

    #[test]
    fn leaves_ordinary_output_alone() {
        let text = "error[E0308]: mismatched types\n  --> src/main.rs:4:5";
        assert_eq!(redact(text), text);
    }
}
