Windows 10 / 11 x64 便携版，下载后直接运行，无需安装，不依赖 .NET / VC++ 运行库。

| 文件 | 说明 |
|---|---|
| `PathTrace.exe` | 图形界面。首次运行需要管理员权限（TCP / UDP 探测依赖 WinDivert 驱动）；未做代码签名，会触发 SmartScreen，点「更多信息 → 仍要运行」即可 |
| `pathtrace-cli.exe` | 命令行版本，与 GUI 共用同一套探测核心；`-p icmp` 模式不需要管理员 |
| `SHA256SUMS.txt` | 两个 exe 的 SHA-256 |

校验：

```bash
sha256sum -c SHA256SUMS.txt
```

```powershell
Get-FileHash -Algorithm SHA256 .\PathTrace.exe
```

第一次用建议先看 [README](https://github.com/xinhaojin/PathTrace#readme)：三种探测协议怎么选、表格和抖动怎么读、遇到全是 `*` 怎么办，都在里面。
