# acrylmicrovm-bubblewrap-sys

Bindings for ACRYL microVMs to [bubblewrap](https://github.com/containers/bubblewrap), the bwrap sandboxing tool, on Linux. bubblewrap stays under its own licence (LGPL-2.0-or-later) and is a separate work from ACRYL microVMs.

The published crate is a stub. The vendored sources of bubblewrap are not shipped to crates.io, so the build script stops at the bindings; the library that actually runs is the one in the prebuilt runtime the [acrylmicrovm](https://crates.io/crates/acrylmicrovm) crate downloads while it builds. 

ACRYL microVMs is at <https://acryl.dev/acrylmicrovm>, the source and issues at the [main repository](https://github.com/acryldev/acrylmicrovm), and the exact upstream commit and licence texts are in its NOTICE.
