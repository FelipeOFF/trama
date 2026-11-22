//! Os limites dos hooks `http` pela API do motor, como no Claude Code: o `allowedHttpHookUrls`
//! restringe as URLs que rodam, com `*` como curinga, e o `httpHookAllowedEnvVars` restringe as
//! variáveis que entram nos headers. As listas das fontes se somam.

use trama_hooks::HttpPolicy;

#[test]
fn without_a_list_any_url_runs_and_an_empty_list_lets_none_run() {
    let mut policy = HttpPolicy::default();
    assert!(policy.allows_url("https://qualquer.coisa/x"));

    policy.allow_urls([]);

    assert!(!policy.allows_url("https://qualquer.coisa/x"));
    assert!(!policy.allows_url("http://localhost:8080/"));
}

#[test]
fn a_pattern_matches_the_whole_url_with_the_star_as_any_stretch() {
    let mut policy = HttpPolicy::default();
    policy.allow_urls(["https://hooks.example.com/*".to_owned()]);
    policy.allow_urls([
        "http://localhost:*".to_owned(),
        "http://exato/hook".to_owned(),
    ]);

    for allowed in [
        "https://hooks.example.com/",
        "https://hooks.example.com/a/b?c=d",
        "HTTPS://Hooks.Example.COM./a",
        "http://localhost:8080/hooks/pre",
        "http://localhost:/",
        "http://exato/hook",
    ] {
        assert!(policy.allows_url(allowed), "{allowed}");
    }
    for refused in [
        "https://hooks.example.com",
        "http://hooks.example.com/a",
        "https://hooks.example.com.evil.io/a",
        "https://evil.io/https://hooks.example.com/",
        "http://localhost/",
        "http://exato/hook/mais",
        "http://exato/Hook",
    ] {
        assert!(!policy.allows_url(refused), "{refused}");
    }
}

#[test]
fn the_host_of_the_pattern_is_compared_without_case_and_without_the_final_dot() {
    let mut policy = HttpPolicy::default();
    policy.allow_urls([
        "https://API.Example.com./v1/*".to_owned(),
        "http://[::1]:*/*".to_owned(),
        "http://user@Host:9/*".to_owned(),
    ]);

    assert!(policy.allows_url("https://api.example.com/v1/hook"));
    assert!(!policy.allows_url("https://api.example.com/V1/hook"));
    assert!(policy.allows_url("http://[::1]:8080/hook"));
    assert!(policy.allows_url("http://user@host:9/x"));
    assert!(!policy.allows_url("http://other@host:9/x"));
}

#[test]
fn the_lists_of_the_sources_add_up() {
    let mut first = HttpPolicy::default();
    first.allow_urls(["http://a/*".to_owned()]);
    let mut second = HttpPolicy::default();
    second.allow_urls(["http://b/*".to_owned()]);
    second.allow_env_vars(["TOKEN".to_owned()]);

    first.include(&second);
    first.include(&HttpPolicy::default());

    assert!(first.allows_url("http://a/x"));
    assert!(first.allows_url("http://b/x"));
    assert!(!first.allows_url("http://c/x"));
    assert!(first.allows_env_var("TOKEN"));
    assert!(!first.allows_env_var("OTHER"));
    assert!(HttpPolicy::default().allows_env_var("OTHER"));
}
