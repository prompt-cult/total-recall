# Installation

Three routes: a release binary fetched by a version manager, a release binary
downloaded by hand, or a build from source. Every release archive contains the
`total-recall` executable and the release's `SKILL.md` at its root.

## mise

```bash
mise use github:prompt-cult/total-recall
```

mise selects the archive for the OS and CPU from its target triple and verifies
it against the release's `SHA256SUMS`. The older `mise use
ubi:prompt-cult/total-recall` spelling still resolves, but the `github:` backend
is preferred.

## aqua

aqua needs a registry mapping for the release asset layout:

```yaml
packages:
  - type: github_release
    repo_owner: prompt-cult
    repo_name: total-recall
    asset: 'total-recall_{{trimV .Version}}_{{.Arch}}-{{.OS}}.tar.gz'
    format: tar.gz
    replacements:
      amd64: x86_64
      arm64: aarch64
      darwin: apple-darwin
      linux: unknown-linux-gnu
```

## Plain download

Archives are named `total-recall_<version>_<target-triple>.tar.gz`.

```bash
VERSION=0.28.4
TRIPLE=aarch64-apple-darwin
curl -fsSLO "https://github.com/prompt-cult/total-recall/releases/download/v${VERSION}/total-recall_${VERSION}_${TRIPLE}.tar.gz"
curl -fsSLO "https://github.com/prompt-cult/total-recall/releases/download/v${VERSION}/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf "total-recall_${VERSION}_${TRIPLE}.tar.gz"
install -m 0755 total-recall /usr/local/bin/
mkdir -p "${HOME}/.config/opencode/skills/total-recall"
install -m 0644 SKILL.md "${HOME}/.config/opencode/skills/total-recall/SKILL.md"
```

The `skill` CLI command or MCP `skill` tool serves the installed skill. `help`
returns help and version details: the built release version followed by the
generated CLI help page.

Target triples are `aarch64-apple-darwin`, `x86_64-apple-darwin`,
`x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, and
`aarch64-unknown-linux-gnu`.

### Verifying a download

Every release carries `SHA256SUMS` over all five archives, one
`<64 hex digits>  <asset filename>` line per archive. `sha256sum --check
SHA256SUMS` verifies a complete download; `--ignore-missing` verifies only the
archives present. mise reads the same file automatically.

## Build from source

```bash
cargo build --release
./target/release/total-recall --version
./target/release/total-recall --help
```

A source build reports the nearest Git tag or commit. Release automation sets
`TOTAL_RECALL_VERSION` from the tag and compiles that value into every artifact,
so `--version` and the first line of `-h`, `--help`, `help`, and MCP `help` all
identify the built release. The product version is not stored in `Cargo.toml`.

For a vendor-free build with no LLM calls or API key:

```bash
cargo build --release --no-default-features
```

## API key

`INCEPTION_API_KEY` is needed only by Mercury-backed `chat`, uncached
`summarise-from`, and `prior-period-summary` / `recall` / `compact`. Get one at
<https://platform.inceptionlabs.ai>.

Supply it through the environment/MCP environment block, or a `.env` in the
working directory or an ancestor. A spawned server's working directory is
client-controlled, so the registration environment block is the reliable route.
Only a default build loads `.env`.

For CLI `--provider mistral`, set `MISTRAL_API_KEY` instead. Log mining,
`skill`, `help`, and `line_histogram` need no key.

## Requirements

- Stable Rust toolchain, only for building from source
- `INCEPTION_API_KEY` for Mercury-backed tools on a default build
- Optional `MISTRAL_API_KEY` for CLI `--provider mistral`
- `sqlite3` only for the store-vacuum runbook

Licensed `MIT OR Apache-2.0`.
