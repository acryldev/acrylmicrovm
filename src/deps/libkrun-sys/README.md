# acrylmicrovm-libkrun-sys

Bindings for ACRYL microVMs to [libkrun](https://github.com/libkrun/libkrun), the VMM library that boots a micro-VM with its own kernel. libkrun stays under its own licence (Apache-2.0) and is a separate work from ACRYL microVMs.

The vendored libkrun sources are not shipped to crates.io. What a default ACRYL microVMs build uses this crate for is the libkrunfw firmware: `krunfw` fetches its release files (libkrunfw v5.4.0, LGPL-2.1-only, with a Linux kernel under GPL-2.0-only) and bundles them. Building libkrun itself from source is the `krun` feature, used only by the box shim, and it is built from the repository where the vendored sources are.

ACRYL microVMs is at <https://acryl.dev/acrylmicrovm>, the source and issues at the [main repository](https://github.com/acryldev/acrylmicrovm), and the exact upstream commit and licence texts are in its NOTICE.
