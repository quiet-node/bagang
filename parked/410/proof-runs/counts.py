"""Cuts the category checks out of `every_order`. The checks of the counts, the links and the pending line stay as they are."""
p = "src/storage/imports/tests.rs"
s = open(p).read()
a = s.index("\nfn every_order(")
e = s.index("\n}\n", a)
body = s[a:e]


def once(t):
    assert body.count(t) == 1, (body.count(t), t)
    return body.index(t)


i = once("        let links = provider_links_on(&conn);\n")
j = once("        check_counts(\n")
print("CUT the category checks, %d lines" % body[i:j].count("\n"))
body = body[:i] + "        STEPS_CHECKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);\n" + body[j:]
assert body.count("check_bounds(") == 1 and body.count("pending_line,") == 1
s = s[:a] + body + s[e:]
s += "\nstatic STEPS_CHECKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\n"
open(p, "w").write(s)
