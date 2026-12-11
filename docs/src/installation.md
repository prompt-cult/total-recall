# Installation

Release archives contain the `total-recall` executable and `SKILL.md`, the
bundled usage guide. No Rust toolchain or API key is needed to use a release
binary for local log mining.

## mise

```sh
mise use github:prompt-cult/total-recall
```

mise selects the archive for your OS and CPU and verifies it against the
release's `SHA256SUMS`.

## Download a release

Download `total-recall_<version>_<target-triple>.tar.gz` and `SHA256SUMS` from
the [latest release](https://github.com/prompt-cult/total-recall/releases/latest).
The available triples are:

- `aarch64-apple-darwin`
- `x86_64-apple-darwin`
- `x86_64-pc-windows-msvc`
- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`

On macOS or Linux, replace the placeholders and run:

```sh
VERSION=<version>
TRIPLE=<target-triple>
curl -fsSLO "https://github.com/prompt-cult/total-recall/releases/download/v${VERSION}/total-recall_${VERSION}_${TRIPLE}.tar.gz"
curl -fsSLO "https://github.com/prompt-cult/total-recall/releases/download/v${VERSION}/SHA256SUMS"
shasum -a 256 --check --ignore-missing SHA256SUMS
tar -xzf "total-recall_${VERSION}_${TRIPLE}.tar.gz"
install -d "$HOME/.local/bin"
install -m 0755 total-recall "$HOME/.local/bin/total-recall"
install -d "$HOME/.config/opencode/skills/total-recall"
install -m 0644 SKILL.md "$HOME/.config/opencode/skills/total-recall/SKILL.md"
```

On Linux, `sha256sum --check --ignore-missing SHA256SUMS` is equivalent to the
`shasum` command. Ensure `$HOME/.local/bin` is on `PATH`.

The skill directory above is total-recall's default lookup location, regardless
of which harness you use. Set `TOTAL_RECALL_SKILL_PATH` to use another location.

On Windows, extract the archive and put `total-recall.exe` on `PATH`. Set
`TOTAL_RECALL_SKILL_PATH` to the absolute path of `SKILL.md`; the default skill
lookup uses `HOME`.

## Build from source

A stable Rust toolchain is required only for this route:

```sh
cargo build --release
./target/release/total-recall --version
./target/release/total-recall --help
```

The default build is vendor-free and keeps all lossless log-mining tools. To
compile optional lossy summary-LLM tools, select a vendor:

```sh
cargo build --release --features mercury
cargo build --release --features mistral
```

MCP still hides those three tools until the compiled-in provider's key is
configured; see [Configuration](configuration.md#optional-llm-summaries).

To install the built binary on `PATH`:

```sh
cargo install --path . --locked
```

## Verify the installation

```sh
total-recall --version
total-recall --help
total-recall skill
```

Next, follow [MCP setup](mcp-setup.md) or use a store-backed CLI command such as
`total-recall --harness opencode list`. API keys are optional and are only
needed for the LLM-backed tools described in
[Configuration](configuration.md#optional-llm-summaries).
