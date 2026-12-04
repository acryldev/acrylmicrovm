# acrylmicrovm-e2fsprogs-sys

Bindings for ACRYL microVMs to [e2fsprogs](https://github.com/tytso/e2fsprogs), the mke2fs tool that makes the scratch disk a micro-VM boots with. e2fsprogs stays under its own licence (GPL-2.0) and is a separate work from ACRYL microVMs.

The published crate is a stub. The vendored sources of e2fsprogs are not shipped to crates.io, so the build script stops at the bindings; the library that actually runs is the one in the prebuilt runtime the [acrylmicrovm](https://crates.io/crates/acrylmicrovm) crate downloads while it builds. 

ACRYL microVMs is at <https://acryl.dev/acrylmicrovm>, the source and issues at the [main repository](https://github.com/acryldev/acrylmicrovm), and the exact upstream commit and licence texts are in its NOTICE.
