# vrcage-relay

The OSCQuery and OSC bridge between the sandbox and the host, on `vrchat_osc`.

Each half runs `VRChatOsc` in its own network namespace and mirrors the other side's services as local proxies, named with the `-vrcage` suffix so a proxy never collides with what it mirrors.
The inner half announces VRChat on the host; the host half announces host OSCQuery apps inside the sandbox.
Apps without OSCQuery use VRChat's plain OSC ports (`relay.osc_in`, `relay.osc_out`), carried over the same connection.

`vrchat_osc` is vendored at `vendor/vrchat_osc` (pinned with `[patch.crates-io]`) so registered service names keep their case (upstream lowercases them, and apps match the `VRChat-Client-` prefix case-sensitively), and so `update_parameters` can replace a proxy's tree without moving it to new ports.

## Modules

- `lib.rs`: the `relay` config section, `run(Side, UnixStream, Config)`, discovery, proxies, plain OSC and the avatar-change refresh of VRChat's tree.
- `proto.rs`: `ServiceUp`, `Osc` and `PlainOsc` messages, length-prefixed JSON.
- `state.rs`: discovery and trust bookkeeping without I/O.

## Invariants

- The inner half runs beside VRChat and is untrusted.
- The host half only sends to services it discovered and verified itself (their OSCQuery tree fetch succeeded), caps proxies, and never opens or connects to anything the inner half names.
- Proxy trees are snapshots; VRChat's is refetched on `/avatar/change` and updated in place, so apps keep the proxy's ports.
- Messages are read in a dedicated task: `proto::recv` is not cancel-safe and must never be a `select!` branch.

## Testing

`cargo test -p vrcage-relay` covers the message format, the trust rules and bundle inspection.
End to end: a host OSCQuery app (such as poibox) discovers the sandboxed VRChat's proxy, and plain OSC reaches VRChat.
