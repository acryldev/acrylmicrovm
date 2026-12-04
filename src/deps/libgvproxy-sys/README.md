# acrylmicrovm-libgvproxy-sys

Bindings for ACRYL microVMs to [gvisor-tap-vsock](https://github.com/containers/gvisor-tap-vsock), the user-space network stack that gives each micro-VM its network through gvproxy. gvisor-tap-vsock stays under its own licence (Apache-2.0) and is a separate work from ACRYL microVMs.

The published crate is a stub. The vendored sources of gvisor-tap-vsock are not shipped to crates.io, so the build script stops at the bindings; the library that actually runs is the one in the prebuilt runtime the [acrylmicrovm](https://crates.io/crates/acrylmicrovm) crate downloads while it builds. 

ACRYL microVMs is at <https://acryl.dev/acrylmicrovm>, the source and issues at the [main repository](https://github.com/acryldev/acrylmicrovm), and the exact upstream commit and licence texts are in its NOTICE.
