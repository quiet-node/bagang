use super::StandIn;

#[test]
fn a_loopback_ip_address_with_a_port_is_accepted() {
    for (text, base) in [
        ("127.0.0.1:9000", "http://127.0.0.1:9000"),
        ("127.8.9.10:1", "http://127.8.9.10:1"),
        ("[::1]:9000", "http://[::1]:9000"),
        ("[0:0:0:0:0:0:0:1]:65535", "http://[::1]:65535"),
    ] {
        assert_eq!(
            StandIn::parse(text).map(StandIn::base).as_deref(),
            Some(base),
            "{text}"
        );
    }
}

#[test]
fn every_other_address_is_refused() {
    for text in [
        // A host name, whatever it resolves to.
        "localhost:9000",
        "localhost.:9000",
        "127.0.0.1.nip.io:9000",
        "sandbox.plaid.com:443",
        // Not a loopback address.
        "0.0.0.0:9000",
        "[::]:9000",
        "10.0.0.1:9000",
        "126.255.255.255:9000",
        "128.0.0.1:9000",
        "169.254.169.254:80",
        "[::2]:9000",
        "[fe80::1]:9000",
        "[::ffff:10.0.0.1]:9000",
        "[::ffff:127.0.0.1]:9000",
        // No port, or one nothing can listen on.
        "127.0.0.1",
        "127.0.0.1:",
        "127.0.0.1:0",
        "127.0.0.1:65536",
        "::1",
        "[::1]",
        "[::1]:0",
        // The port of a release build, which may be running on this computer.
        "127.0.0.1:12507",
        "127.0.0.2:12507",
        "[::1]:12507",
        // More than an address and a port.
        "http://127.0.0.1:9000",
        "https://127.0.0.1:9000",
        "127.0.0.1:9000/",
        "127.0.0.1:9000/path",
        "127.0.0.1:9000?query",
        "127.0.0.1:9000#fragment",
        "user@127.0.0.1:9000",
        "user:secret@127.0.0.1:9000",
        "127.0.0.1:9000@example.com",
        "127.0.0.1:9000@example.com:443",
        "127.0.0.1:9000\\@example.com",
        "[::1%1]:9000",
        "[::1%0]:9000",
        "[::1%000]:9000",
        // Another spelling of an IP address, which a resolver may read as one.
        "127.1:9000",
        "2130706433:9000",
        "0x7f000001:9000",
        "0177.0.0.1:9000",
        "127.0.0.1:+9000",
        "::1:9000",
        // Spaces and nothing.
        " 127.0.0.1:9000",
        "127.0.0.1:9000 ",
        "127.0.0.1:9000\n",
        "127.0.0.1:9000\r\nHost: example.com",
        ":9000",
        "",
    ] {
        assert_eq!(StandIn::parse(text), None, "{text:?}");
    }
}
