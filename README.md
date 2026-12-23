<p align="center">
  <img src="assets/wedock.png" alt="WeDock" width="80" />
</p>

<h1 align="center">WeDock</h1>

<p align="center">
  Windows 11 x64 轻量微信多窗口聚合容器，使用 Rust 与原生 Win32 / Direct2D 构建。
</p>

<p align="center">
  <strong>v1.0.0（本地版）</strong> · Windows 11 x64 · MIT License
</p>

---

WeDock 将同一桌面中已登录的多个微信主窗口收拢到带账号侧栏的原生窗口内，提供账号切换、排序、未读汇总、备注与头像标识及安全退出恢复；仅做窗口整理，不提供多开。预留更新源 `guobingke/WeDock`（未上线），打包版默认关闭自动检查。

## 界面预览

> 截图取自真实程序界面，配合隔离模拟账号与演示数据生成，非私人微信。

![WeDock 主界面](assets/screenshots/overview.png)

| 紧凑侧栏 | 深色模式 |
| :---: | :---: |
| ![紧凑侧栏](assets/screenshots/compact.png) | ![深色模式](assets/screenshots/dark.png) |

<details>
<summary>设置面板</summary>
<br />
<p align="center"><img src="assets/screenshots/settings.png" alt="设置面板" width="340" /></p>
</details>

## 上手与操作

1. **接入微信**：先登录一个或多个微信主窗口（支持 `Weixin.exe` / `WeChat.exe`），运行 `WeDock.exe`。默认启动自动接入，也可在「添加账号」或「设置 → 窗口管理」中定位、单独接入/弹出或一键接入。
2. **首次取头像**：多账号接入后可依次切换各账号并等几秒；目标微信左上角头像区域可见且无遮挡时自动读取。
3. **操作与标识**：支持拖拽排序、右键「移到首位」、收展侧栏与「跟随系统 / 浅色 / 深色」主题；右键账号或按 `F2` 可改备注（最多 16 字符）并切换头像模式（使用头像 / 备注首字配 6 色色盘 / 本地头像）。
4. **未读提醒与跳转**：
   - 默认兼容模式（`wechat_compat=true`）不启动窗口打印角标线程，主要依赖标题、系统通知和可确定归属的托盘提醒，结果可能不完整。
   - 「只看未读」过滤列表；默认模式下「下一个未读」按侧栏顺序循环切换有未读的账号，不点击会话、不按未读数排序。托盘未读直达按未读数优先。
   - 若自行关闭兼容模式（`wechat_compat=false`），会额外尝试读取会话列表可访问性标签和窗口画面用于会话定位与角标采样。

### 侧栏快捷键

仅焦点位于侧栏时生效，进入聊天区后交回微信处理。

| 功能 | 快捷键 | 功能 | 快捷键 |
| :--- | :--- | :--- | :--- |
| 只看未读 / 显示全部 | `Alt + U` | 修改备注与标识 | `F2` |
| 下一个未读 | `Alt + ↓` | 调整账号顺序 | `Ctrl + ↑ / ↓` |
| 展开 / 收起侧栏 | `Alt + B` | 刷新发现窗口 | `F5` |
| 打开账号菜单 | `Shift + F10` | 关闭浮层 / 取消 | `Esc` |

## 关闭与退出

- **右上角 `×`**：默认收起到系统托盘，不关闭微信。微信 4.x 兼容模式下宿主接管关闭按钮；旧版 `WeChatMainWndForPC` 不覆盖其按钮。
- **托盘与弹出**：单击托盘恢复窗口（有未读时直达）；右键可恢复、查看未读、切主题、开关自启或退出。单窗口可随时弹出恢复独立运行。
- **彻底退出**：经托盘右键「退出并恢复所有窗口」或「设置 → 退出应用」（二次确认）。退出前恢复全部窗口；若有窗口未响应则取消退出并提示重试。

## 账号识别、配置与限制

- **昵称与头像**：自动昵称取自微信通过系统 UIA 公开的本人显示名（非微信号）；自动头像仅在左上角头像小区域可见且无遮挡时于内存读取，不落盘，不要求前台。不保证适配所有微信版本；未开放可访问性或暂不可读时回退编号/首字，并可手动设置。
- **备注与同名**：备注优先，清空恢复昵称。未识别昵称时编辑的标识先应用于当前窗口，识别后可保存；窗口备注也可能按进程临时键写入配置。昵称不保证唯一，同时检测到同名时手改仅限当前窗口。
- **本地配置（`WeDock.json`）**：保存于 `WeDock.exe` 同目录，可能写入窗口状态、昵称排序、备注及自定义图片路径等，**请勿分享**。
- **限制**：仅面向 Windows 11 x64；仅整理已登录微信主窗口，不接入登录窗或辅助子窗；需与微信保持相同权限级别（受 UIPI 限制）。

## 性能设计

- 纯 Rust + 原生 Win32 / Direct2D / DirectWrite（本地图片按需用 `gdiplus.dll` 解码），无 WebView；Release 启用 `lto = "thin"`、`strip = true`、`codegen-units = 1`。
- 渲染与业务解耦，支持 Per-Monitor V2 高 DPI 与减少动画；以 `SetWinEventHook` / Shell Hook 驱动事件，缩放时延后重排，后台探测带门控与退避节流。

## MSVC Release 构建与测试

要求：Windows 11 x64、Rust（`x86_64-pc-windows-msvc`）及 Visual Studio Build Tools（MSVC + Windows SDK）。

```powershell
# Release 构建（输出 target\release\WeDock.exe）
cargo build --release --locked

# 单元测试与隔离桌面集成测试（建议单线程，不触碰真实微信）
cargo test --release --locked -- --test-threads=1

# 头像测试：隔离桌面用模拟窗口绘制替代物理屏幕输入，其余识别与渲染链路真实执行
powershell -ExecutionPolicy Bypass -File tests/desktop/avatars.ps1

# 可选：隔离桌面性能自测（#[ignore]）
cargo test --release --locked --test desktop bench::two_wechat -- --ignored --exact --nocapture --test-threads=1
```

## 来源与许可

- 基于 [Oct1AtJoe/FocusWindow](https://github.com/Oct1AtJoe/FocusWindow) 的 MIT 代码独立演进，保留原作者 **Oct1AtJoe** 署名与来源链接，许可条款见 [LICENSE](LICENSE)。
- 本项目为第三方窗口整理工具，与腾讯及微信无官方关联；“微信”与“WeChat”为其各自权利人商标。
