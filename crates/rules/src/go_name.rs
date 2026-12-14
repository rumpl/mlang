//! Exported Go names preserve explicit capitals and canonicalize whole words.
pub(crate) fn exported(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for segment in name.split(|c: char| !c.is_alphanumeric()) {
        let mut start = 0;
        let mut previous = None;
        for (i, c) in segment.char_indices() {
            if c.is_uppercase()
                && previous.is_some_and(|p: char| {
                    !p.is_uppercase()
                        || (i - start > 1
                            && segment[i..].chars().nth(1).is_some_and(char::is_lowercase))
                })
            {
                append(&mut out, &segment[start..i]);
                start = i;
            }
            previous = Some(c);
        }
        append(&mut out, &segment[start..]);
    }
    out
}

fn append(out: &mut String, word: &str) {
    let Some(first) = word.chars().next() else {
        return;
    };
    // Don't re-case explicit acronyms (including plurals such as IDs).
    match word {
        "oauth" | "Oauth" => out.push_str("OAuth"),
        "etag" | "Etag" => out.push_str("ETag"),
        "mib" | "Mib" => out.push_str("MiB"),
        "gib" | "Gib" => out.push_str("GiB"),
        "kib" | "Kib" => out.push_str("KiB"),
        _ => {
            let lower = word.to_ascii_lowercase();
            let singular = lower.strip_suffix('s').unwrap_or(&lower);
            let initialism = |s: &str| {
                matches!(
                    s,
                    "api"
                        | "ascii"
                        | "cpu"
                        | "css"
                        | "dns"
                        | "eof"
                        | "gpu"
                        | "guid"
                        | "html"
                        | "http"
                        | "https"
                        | "id"
                        | "ip"
                        | "json"
                        | "pat"
                        | "pid"
                        | "rpc"
                        | "sdk"
                        | "sql"
                        | "ssh"
                        | "tcp"
                        | "tls"
                        | "udp"
                        | "uid"
                        | "uri"
                        | "url"
                        | "uuid"
                        | "xml"
                )
            };
            if initialism(&lower) {
                out.push_str(&lower.to_ascii_uppercase())
            } else if initialism(singular) {
                out.push_str(&singular.to_ascii_uppercase());
                out.push('s')
            } else {
                out.extend(first.to_uppercase());
                out.push_str(&word[first.len_utf8()..]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn go_word_boundaries() {
        for (input, expected) in [
            ("idempotencyKey", "IdempotencyKey"),
            ("hostIp", "HostIP"),
            ("providerAccountId", "ProviderAccountID"),
            ("withCloudHTTPClient", "WithCloudHTTPClient"),
            ("withOAuthScopes", "WithOAuthScopes"),
            ("withSpecPolicyIDs", "WithSpecPolicyIDs"),
            ("cpus", "CPUs"),
            ("memoryMib", "MemoryMiB"),
            ("oauthServiceTypes", "OAuthServiceTypes"),
            ("idToken", "IDToken"),
            ("marshalJSON", "MarshalJSON"),
            ("patAuth", "PATAuth"),
            ("path", "Path"),
        ] {
            assert_eq!(super::exported(input), expected);
        }
    }
}
