# Rust SDK (short)

Besides C#, FossAi has a Rust SDK: the crate `fossai-sdk` (windows, drawing, input, files, dialogs, system info) and the tool
`cargo fossai new|build|pack|run|key`. It needs the FossAi source tree and Rust nightly, so it is **not part of this installer**.

Documentation lives in the FossAi source tree (in Russian):

- `docs/sdk/README.md` - first program in 15 minutes;
- `docs/sdk/API.md` - overview of the modules;
- `docs/sdk/PACKAGES.md` - the `.fpk` format and permissions (the C# side is in [packages](packages.md));
- `docs/sdk/COMPAT.md` - compatibility rules;
- `examples/hello` - a sample program.

The C# SDK and the Rust SDK share the same package format, permissions and `ApiVersion` (`FossAiRuntime.ApiVersion` = `fossai_sdk::API_VERSION`).
