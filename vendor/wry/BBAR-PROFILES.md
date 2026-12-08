# bBar WebView2 profile fallback patch

When a profile name is explicitly requested, failure to obtain
`ICoreWebView2Environment10` now returns an error. The upstream fallback to
`CreateCoreWebView2Controller` would use the default profile and silently
violate plugin data separation. Callers without an explicit profile keep
the upstream fallback. This complements the crate's existing profile support
and other bBar patches.
