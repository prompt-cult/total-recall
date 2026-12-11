# 安装

发布压缩包包含 `total-recall` 可执行文件与 `SKILL.md`（内置用法指南）。使用发布二进制进行本地日志挖掘，既不需要 Rust 工具链，也不需要 API 密钥。

## mise

```sh
mise use github:prompt-cult/total-recall
```

mise 会根据你的操作系统和 CPU 选择对应的压缩包，并对照发布的 `SHA256SUMS` 进行校验。

## 下载发布版

从[最新发布页](https://github.com/prompt-cult/total-recall/releases/latest)下载 `total-recall_<version>_<target-triple>.tar.gz` 与 `SHA256SUMS`。可用的 target triple 包括：

- `aarch64-apple-darwin`
- `x86_64-apple-darwin`
- `x86_64-pc-windows-msvc`
- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`

在 macOS 或 Linux 上，替换占位符并运行：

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

在 Linux 上，`sha256sum --check --ignore-missing SHA256SUMS` 与上面的 `shasum` 命令等价。确保 `$HOME/.local/bin` 在 `PATH` 中。

无论使用哪种 harness，上面的技能目录都是 total-recall 的默认查找位置。设置 `TOTAL_RECALL_SKILL_PATH` 可以使用其他位置。

在 Windows 上，解压压缩包并把 `total-recall.exe` 放入 `PATH`。将 `TOTAL_RECALL_SKILL_PATH` 设置为 `SKILL.md` 的绝对路径；默认技能查找使用 `HOME`。

## 从源码构建

只有这条路径需要稳定的 Rust 工具链：

```sh
cargo build --release
./target/release/total-recall --version
./target/release/total-recall --help
```

默认构建不含提供商，并保留所有无损日志挖掘工具。要编译可选的有损摘要 LLM 工具，请选择提供商：

```sh
cargo build --release --features mercury
cargo build --release --features mistral
```

即使编译了提供商，MCP 仍会在其密钥配置好之前隐藏这三个工具；参见[配置](configuration-CN.md#可选-llm-摘要)。

将构建产物安装到 `PATH`：

```sh
cargo install --path . --locked
```

## 验证安装

```sh
total-recall --version
total-recall --help
total-recall skill
```

接下来，按照[MCP 设置](mcp-setup-CN.md)操作，或使用面向存储的 CLI 命令，例如 `total-recall --harness opencode list`。API 密钥是可选的，仅在[配置](configuration-CN.md#可选-llm-摘要)中描述的 LLM 支持的工具需要。
