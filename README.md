# TideTTY

TideTTY 是用 Rust 编写的轻量 SSH 客户端，专为 Apple Silicon Mac 设计。多台服务器的终端、文件和任务进度，都能在同一个窗口里查看。

**[下载 macOS 版 · v0.1.31 Alpha（DMG）](https://github.com/chenhaoren111/TideTTY/releases/download/v0.1.31/TideTTY-0.1.31-macos-arm64.dmg)**　·　[版本说明](https://github.com/chenhaoren111/TideTTY/releases/tag/v0.1.31)　·　[使用指南](docs/guide.md)

<img src="previews/TideTTY-SFTP.png" alt="TideTTY 多标签 SSH 终端与右侧 SFTP 文件面板" width="760">

## 功能亮点

- **在终端里看结果**　按住 ⌘ 单击远程路径，直接预览图片、翻阅 PDF，或在 SFTP 中打开目录。
- **和访达双向拖放**　把文件或整个文件夹拖进 SFTP 面板即可上传，拖回访达即可下载。
- **远程使用 Codex**　按 ⌘V 把 Mac 截图粘贴到远程 Codex CLI。任务运行时，标签边缘会有流光提示。
- **多标签管理**　拖动标签排序，右键重命名，断线后在原标签一键重连。后台会话持续接收输出，界面只绘制当前标签。
- **按标签共享本机代理**　自动检测或手动指定 Mac 代理端口，通过 SSH 隧道共享给远程终端，无需修改 `.bashrc`。

## 安装与更新

打开 DMG，将 **TideTTY** 拖到「应用程序」。升级前请先结束传输和远程会话，再退出旧版。

当前为 Alpha 预览版，未经 Apple Developer ID 签名和公证。请先 [校验安装包](docs/guide.md#安装与更新)。

[SHA-256 校验文件](https://github.com/chenhaoren111/TideTTY/releases/download/v0.1.31/TideTTY-0.1.31-macos-arm64.dmg.sha256)　·　[端口转发](docs/guide.md#端口转发)　·　[技术说明与性能实测](docs/engineering.md)
