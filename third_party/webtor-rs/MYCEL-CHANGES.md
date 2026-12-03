# Mycel's changes to webtor-rs

This directory is a vendored copy of [webtor-rs](https://github.com/voltrevo/webtor-rs) (MIT, see
`LICENSE`), with the Arti crates it vendors under `vendor/arti` (MIT or Apache-2.0). Mycel modified it to
run Tor reliably inside the Mycel web app:

- consensus signature validation against the directory authorities, full relay directory, bandwidth-weighted
  relay selection with family and /16 exclusion, exits that accept port 443;
- streaming HTTP responses (`requestStream`), consensus served by Mycel and verified in the browser
  (`setConsensusUrl`);
- fixes in the Snowflake transport stack (SMUX window updates, KCP timers and packet boundaries);
- Vegas congestion control, warning-level logging;
- Mycel node transports: `MycelNode` (WebSocket to a Mycel node, Tor guard chosen by the client) and
  `MycelRtc` (WebRTC to a Mycel node, introduced by Mycel's signaling).

The changes are under the same MIT license as the original.
