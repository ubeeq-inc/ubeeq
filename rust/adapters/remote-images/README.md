# Bounded remote image reader

`ubeeq_remote_images::fetch(source, limit)` reads a single, previously authorized HTTPS image. This adapter has no binary, service, default endpoint or persistent storage. It requires a Tokio runtime with networking and time enabled.

The caller owns tenant, Creator and cell authorization. Restrict the approved source and apply network egress controls in the host. Do not accept arbitrary client URLs as a proxy. Use a public URL without embedded secrets. The query is sent to that origin. Do not log it.

- Require a dotted DNS name, TLS on port 443 and no user information. Reject literals, local names, malformed labels and controls. Drop fragments.
- Resolve once under a five-second deadline. Require every address to pass the public address policy. This deliberately excludes reserved IPv4 ranges, IPv4-mapped IPv6, and IPv6 outside the supported global ranges, including 2001 and 2002 prefixes.
- Pin the first answer for the connection and verify the peer. Keep TLS hostname verification. Disable redirects, proxies and transparent decompression. Limit each read to 15 seconds and the request including body to 30 seconds.
- Require HTTP 200 and a single accepted media type. Bound both the declared and streamed body to the smaller of the caller's limit and 10 MiB. Check the MIME signature. Return only bytes and normalized MIME or a typed error without address, path, query or transport detail.

The caller must decode with independent pixel, frame and memory limits, verify any expected digest and recheck source ownership, authority and visibility before reuse. Headers and signatures alone cannot prove an image is safe to render.

Run `cargo test --locked` in this directory. Tests use synthetic address sets and in-memory HTTP responses. No external service or name lookup is required.
