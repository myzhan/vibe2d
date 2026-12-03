# AGENTS.md — Vibe2D AI Agent 指南

本文件为 AI Agent（大语言模型、代码助手）提供 Vibe2D 项目的完整上下文。在修改任何代码之前请先阅读本文件。

## 项目概述

Vibe2D 是一个**对 AI 友好的 2D 游戏引擎**，使用 Rust 编写。它采用 **Ebiten/Love2D 风格**的 API —— 实现一个带有 `new()`、`update()`、`draw()` 方法的 `Game` trait 就能创建游戏。无需 ECS，无需模板代码。

- **语言**：Rust（edition 2024）
- **构建系统**：Cargo workspace
- **许可证**：MIT
- **最小概念**：一个 `game.yaml` 配置文件 + 一个实现 `Game` trait 的 `main.rs`

## 仓库结构

```
vibe2d/
├── Cargo.toml                  # Workspace 根配置，列出所有成员
├── crates/
│   ├── vibe2d/                 # 主引擎 crate（Game trait、Context、Screen、run()）
│   │   └── src/
│   │       ├── lib.rs          # 入口：run()、GameBridge、VDP 请求路由
│   │       ├── game.rs         # Game trait 定义
│   │       ├── context.rs      # Context 结构体（assets、audio、ui_state）
│   │       ├── screen.rs       # Screen 结构体（draw_sprite、draw_text 等）
│   │       ├── tilemap.rs      # 分层地图与视口裁剪绘制，tilemap/tiled.rs 导入 Tiled JSON
│   │       └── config.rs       # GameConfig，从 game.yaml 解析
│   ├── vibe_render/            # 基于 wgpu 的 sprite batch 渲染器 + 字体 atlas
│   │   └── src/
│   │       ├── renderer.rs     # Renderer、DrawCommand（含 shader_id）、sprite 批处理、截图
│   │       ├── font.rs         # Font（fontdue lazy 字形 atlas，按需 rasterize、按需扩容）
│   │       ├── texture.rs      # Texture、TextureId
│   │       ├── shader.rs       # 自定义片段 shader：ShaderId、ShaderUniforms、create_fragment_shader
│   │       ├── shader_common.wgsl  # 所有管线共享的 preamble（顶点阶段 + 纹理/uniform 绑定）
│   │       └── sprite.wgsl     # 内置管线只剩的默认片段函数 fs_main
│   ├── vibe_platform/          # 平台抽象层（winit + wgpu 桌面端）
│   │   └── src/
│   │       ├── gamepad.rs      # gilrs → vibe_input 翻译 + 震动播放（`gamepad` feature）
│   │       └── headless.rs     # 无窗口循环与按需离屏截图
│   ├── vibe_input/             # InputState + action 映射（键盘 + 鼠标 + 手柄）
│   ├── vibe_asset/             # AssetManager（纹理、字体，名称→ID 查找）
│   │   └── src/aseprite.rs     # 用 serde_json 将图集元数据导入动画片段
│   ├── vibe_audio/             # AudioEngine（rodio，WAV 播放）
│   ├── vibe_debug/             # VDP WebSocket 服务（tokio，JSON-RPC 2.0）
│   ├── vibe_ui/                # 即时模式 UI 系统
│   │   └── src/
│   │       ├── context.rs      # UiContext（label、button、panel、text_input、scroll_list）
│   │       ├── state.rs        # UiState（跨帧持久状态）
│   │       ├── layout.rs       # Anchor、LayoutDirection、定位
│   │       ├── style.rs        # PanelStyle、Color 常量
│   │       ├── response.rs     # WidgetResponse（clicked、submitted 等）
│   │       ├── id.rs           # WidgetId
│   │       └── vdp.rs          # VdpUiAction、WidgetSnapshot
│   ├── vibe_test/              # 测试工具库：VdpClient + GameHarness（游戏集成测试用，dev-dep）
│   ├── vibe_aoi/               # 空间查询库（AOI / broadphase）—— 独立工具库，不进 Context
│   │   └── src/
│   │       ├── lib.rs          # 入口：Shape、AoiWorld、EntityId、ObserverId、AoiEvent、RaycastHit
│   │       ├── shape.rs        # Shape 枚举（Point/Circle/Aabb）+ intersects/contains_point
│   │       ├── world.rs        # AoiWorld 高层 API + handle_vdp（feature-gated）
│   │       ├── bruteforce.rs   # 线性扫描后端（小规模 / 测试 oracle）
│   │       ├── grid.rs         # 均匀网格后端（默认）
│   │       ├── observer.rs     # Observer + AoiEvent::Enter/Leave
│   │       └── raycast.rs      # ray_vs_shape（Point/Circle/Aabb）
│   └── vibe_physics/           # AABB 运动学碰撞，复用 vibe_aoi 做 broadphase
├── tools/
│   └── vibe-cli/               # CLI 工具：vibe new/inspect/rpc/screenshot/scenario
├── examples/
│   ├── flappy-bird/            # 完整的 Flappy Bird 游戏（约 480 行）
│   ├── tetris/                 # 俄罗斯方块
│   ├── mari0/                  # 马里奥风格游戏
│   ├── ui/                     # UI 系统演示
│   ├── aoi-demo/               # AOI 演示：移动圆 + 散点 + Observer enter/leave
│   ├── gamepad/                # 手柄测试器（按键网格 / 摇杆 / 扳机 / action / 震动）
│   ├── shader-demo/            # 自定义片段 shader、离屏目标和全屏后处理
│   └── platformer/             # Relay Run，分层地图与单向平台演示
├── docs/
│   ├── architecture.md         # 详细架构文档
│   ├── vdp.md                  # VDP 协议规范
│   ├── ui.md                   # UI 系统设计文档
│   ├── shader.md               # 自定义片段 shader 使用与实现
│   └── aoi.md                  # AOI 模块设计文档
└── skills/
    └── vdp.md                  # LLM skill 文件，用于 VDP 交互
```

## Crate 依赖关系

```
游戏 crate（如 flappy-bird）
  ├── [dependencies]
  │     ├── vibe2d
  │     │     ├── vibe_render      （wgpu 渲染）
  │     │     ├── vibe_platform    （winit 窗口/事件循环；可选 gilrs 手柄轮询）
  │     │     ├── vibe_input       （键盘/鼠标/手柄状态）
  │     │     ├── vibe_asset       （纹理/字体加载）
  │     │     ├── vibe_audio       （rodio 音效播放）
  │     │     ├── vibe_ui          （即时模式 UI）
  │     │     └── vibe_debug       （可选，通过 "vdp" feature 启用）
  │     ├── vibe_aoi               （可选；空间查询库，按需引入）
  │     └── vibe_physics           （可选；运动学碰撞，依赖 vibe_aoi）
  └── [dev-dependencies]
        └── vibe_test              （可选，VDP 集成测试工具库；仅在 `cargo test` 时拉取）
```

**注意**：`vibe_aoi` 故意**不**作为 `vibe2d` 的子依赖、**不**进 `Context`。它是**可选的独立工具库**，只有用得到空间查询（broadphase、AOI、raycast、enter/leave 事件）的游戏才在自己的 `Cargo.toml` 里直接 `vibe_aoi.workspace = true`。理由见 `docs/aoi.md`。游戏自己持有 `AoiWorld` 实例并通过 `handle_vdp()` 转发 `aoi.*` 方法（详见下方「添加新 VDP 方法」一节和 `examples/aoi-demo`）。

CLI 的 `vibe scenario run` 使用 `vibe_test` 的 `vdp` feature 启动并控制测试游戏子进程。

## 核心 API

详细的 API 参考、配置格式和 VDP 协议用法见 **[docs/api.md](docs/api.md)**。

以下是最小概念速览：

- **`Game` trait**：实现 `new()` / `update()` / `draw()` 三个方法即可创建游戏
- **`Context`**：引擎上下文，包含 `assets`、`audio`、`ui_state`、`virtual_width/height`
- **`Screen`**：渲染目标，提供 `draw_sprite()`、`draw_text()` 等绘制方法
- **`InputState`**：输入查询，支持 action 映射（`is_action_just_pressed("jump")`）
- **`game.yaml`**：声明式配置窗口、资源、输入映射、VDP 调试

## 关键设计模式

### Take/Swap 模式

Rust 的借用检查器禁止同时可变借用。引擎使用 `std::mem::take()` 在每次回调前将 `AssetManager`、`AudioEngine` 和 `UiState` 从 `GameBridge` 移出到 `Context` 中，回调后再移回：

```rust
let mut ctx = Context {
    assets: std::mem::take(&mut self.assets),   // 移出
    audio: std::mem::take(&mut self.audio),
    ...
};
game.update(&mut ctx, dt, input);
self.assets = ctx.assets;                       // 移回
self.audio = ctx.audio;
```

这发生在 `crates/vibe2d/src/lib.rs` 的 `on_init()`、`on_update()` 和 `on_render()` 中。

**添加新引擎资源时**：遵循相同模式 —— 在 `GameBridge` 和 `Context` 中都添加字段，并在三个 take/swap 位置都包含它。

### PlatformCallbacks 解耦

引擎核心（`vibe2d`）不依赖任何特定窗口系统。`vibe_platform` 通过 `PlatformCallbacks` trait 回调引擎：

```
vibe_platform::run_desktop(config, callbacks)
    ├── callbacks.on_init()     → GameBridge 加载资源
    ├── callbacks.on_update()   → GameBridge 更新游戏
    └── callbacks.on_render()   → GameBridge 渲染帧
```

### 帧生命周期

```
每帧（约 60Hz）：
  1. 计算 dt
  2. [VDP] 自动释放上一帧的 tap/click 输入
  3. [VDP] 处理 VDP 请求（try_recv，非阻塞）
  4. [VDP] 将模拟输入注入 InputState
  5. game.update(ctx, dt, input)      — 游戏逻辑
  6. game.update_ui(ctx, input)       — 构建 UI（缓存绘制命令）
  7. game.draw(ctx, screen)           — 渲染游戏世界
  8. 回放 UI 缓存的绘制命令           — UI 绘制在最顶层
  9. GPU sprite batch 渲染            — 按纹理分批，draw_indexed
  10. input.begin_frame()             — 清空 just_pressed/just_released
```

### Sprite Batch 渲染

所有 `draw_sprite()` 调用会将 `DrawCommand` 结构体排入队列。渲染时，命令按 `texture_id` 分组，以最少的 GPU draw call 进行绘制。

### UI 系统（即时模式 + 持久状态）

UI 在 `update_ui()` 中构建（update 阶段，而非 draw 阶段），因为 `draw()` 的签名是 `&self` + `&Context`（不可变，无输入访问权限）。绘制命令缓存在 `UiState.cached_draw_commands` 中，渲染时回放。详细用法见 [docs/api.md](docs/api.md#ui-系统)。

## Feature Flags

### `vdp`（默认启用，可编译时剥离）

控制 Vibe Debug Protocol —— 用于运行时检查、状态修改、输入模拟、暂停/步进调试和截图的 WebSocket 服务。

```bash
cargo build                        # VDP 启用（默认）
cargo build --no-default-features  # 剥离 VDP，用于发布
```

所有 VDP 相关代码均使用 `#[cfg(feature = "vdp")]` 门控。添加 VDP 相关功能时，务必添加门控。

Feature 级联：游戏 crate → `vibe2d/vdp` → `vibe_debug` + `serde_json`

**命名统一**：整个 workspace 中凡是与 VDP 相关的 feature 一律叫 `vdp`（不要自造 `debug`、`harness`、`client` 等别名）：

| Crate | `vdp` feature 含义 |
|-------|------------------|
| `vibe2d` | 启用运行时 VDP WebSocket 服务端 |
| `vibe_test` | 启用 VDP 客户端 + 进程 harness（测试工具库） |
| 游戏 crate | 级联开启 `vibe2d/vdp` + `serde_json` |

### `gamepad`（默认启用，可编译时剥离）

通过 [gilrs](https://gitlab.com/gilrs-project/gilrs) 提供手柄输入（按键 / 摇杆 / 扳机 /
连接断开 / 震动）。桌面与 Web 共用同一个 crate（Web 走 `navigator.getGamepads()`）。

```bash
cargo build                                   # 手柄启用（默认）
cargo build --no-default-features             # 剥离手柄（同时也剥离 vdp）
cargo build -p vibe2d --no-default-features --features gamepad   # 只要手柄
```

**为什么留了剥离开关**：gilrs 在 Linux/BSD 上硬链 `libudev`，这是给所有下游引入的
**新系统依赖**（CI 需要 `libudev-dev`），所以必须留逃生口。

| Crate | `gamepad` feature 含义 |
|-------|----------------------|
| `vibe_platform` | 启用 gilrs 轮询后端（`src/gamepad.rs`）。**刻意不进 `default`** —— `vibe2d` 以默认 feature 依赖它，放进 default 这个门就永远剥不掉了 |
| `vibe2d` | 级联开启 `vibe_platform/gamepad` |
| 游戏 crate | 级联开启 `vibe2d/gamepad` |

**关键性质**：`InputState` 上的手柄 API 是**无条件**的（不依赖 gilrs）。关掉 feature 时
所有查询返回 `false`/`0.0`/空，而 **VDP 手柄模拟依然端到端可用**（它直接写 `InputState`）。
所以没有实体手柄、没有 libudev 的机器照样能跑完整的手柄测试。

### `profiling`（默认**关闭**，Tracy Profiler）

集成 [Tracy](https://github.com/wolfpld/tracy) 帧性能分析器，用于查看每帧耗时及 update / render / draw / GPU 各阶段占比。默认关闭，开启后仅编译进桌面构建（wasm 上为 no-op）。

```bash
cargo run -p flappy-bird --features profiling              # 开启采集
cargo run -p flappy-bird                                     # 默认零成本剥离

# 每个 zone 抓 Rust 调用栈。macOS 上分两步（原因见下方“Rust 调用栈”）：
# 0) 先清旧产物：不同 feature 组合会生成多个 flappy_bird-<hash>，
#    下面按 mtime 选产物的写法在残留多版本时会选错（可能选到没 .dSYM 的那个 → [unknown frames]）
rm -rf target/debug/deps/flappy_bird-*
# 1) 带 packed 构建，让 cargo 跑 dsymutil 生成与产物同名的 .dSYM
CARGO_PROFILE_DEV_SPLIT_DEBUGINFO=packed \
  cargo build -p flappy-bird --features profiling-callstacks
# 2) 直接运行 deps 下的编译产物（其 .dSYM 内部文件名与它一致，能被符号化）；
#    不要用 `cargo run`——它跑的是被重命名成带连字符的副本 target/debug/flappy-bird，
#    该副本 .dSYM 内部 DWARF 仍叫 flappy_bird-<hash>，libbacktrace 按 basename 找不到 → 栈全是 [error]。
#    注意 CWD：直接跑产物时 CARGO_MANIFEST_DIR 未设置，需在 example 目录下运行才能找到 game.yaml；
#    用绝对路径调用产物，cd 不影响它自身的 .dSYM 定位。
BIN="$(ls -t "$PWD"/target/debug/deps/flappy_bird-* | grep -v '\.' | head -1)"
(cd examples/flappy-bird && "$BIN")
```

- 通过 `tracing-tracy`（`vibe2d`）把 `TracyLayer` 叠加到桌面 tracing subscriber——现有日志变成 Tracy 消息；`tracy-client`（`vibe_platform` / `vibe_render`）提供帧标记与各阶段 zone。
- 所有埋点用 `#[cfg(all(feature = "profiling", not(target_arch = "wasm32")))]` 门控（Tracy C 客户端不支持 wasm），并封装成各 crate 内的 `zone!` 宏（开启时为 span guard，否则 no-op）。埋点位置：`vibe_platform/desktop.rs` 帧循环（frame_mark + `update`/`render`）、`vibe2d/lib.rs` `on_render`（`draw`）、`vibe_render/renderer.rs` `Renderer::render`（`gpu_submit`）。
- **重连支持**：`tracy-client` 开启了 `ondemand`（`TRACY_ON_DEMAND`），因此可以在游戏运行时随意连接 / 断开 / 重连 Tracy GUI，也支持延迟启动后再连。不开该 feature 时客户端只服务单次会话（首次断开后无法重连）。
- **版本对齐**：Tracy 客户端与 GUI 的协议版本必须一致。当前 crate（`tracy-client` 0.18）内置 **Tracy 0.13.1 / protocol 76**，因此 GUI 需用 Tracy **0.13.1**（`brew install tracy` 的 stable 恰为 0.13.1）。升级 `tracing-tracy`/`tracy-client` 时须同步 GUI 版本,并用 `cargo tree -i tracy-client` 确认只解析出单一 `tracy-client` 版本。
- **Rust 调用栈（macOS 两个坑）**：
  1. Tracy 的**自动采样**（sampling）在 macOS 上没有后端，所以 GUI 里基于采样的每帧 Rust 堆栈始终为空——这是 Tracy 的平台限制，不是 bug。macOS 上想看每帧 Rust 栈的唯一途径是 `--features profiling-callstacks`：它让 `zone!` 用 `span!(name, 32)` 为每个 zone 主动抓取深度 32 的调用栈（走 `backtrace()`，有可感知的每帧开销，故单独 opt-in，不进普通 `profiling`）。
  2. 抓到的栈要能**符号化**成函数名，Tracy 内置的 libbacktrace（`macho.cpp`）会在可执行文件旁找 `.dSYM` 包，并按 `<exe>.dSYM/Contents/Resources/DWARF/<exe-basename>` 拼路径。两个坑叠加：
     - `cargo build` 在 macOS 默认 `split-debuginfo = "unpacked"`——DWARF 留在 `.o` 里、**不生成 `.dSYM`**（表现为栈全 `[error]` / 无函数名）。→ 用 `CARGO_PROFILE_DEV_SPLIT_DEBUGINFO=packed` 让 cargo 跑 `dsymutil`。
     - `cargo run` 跑的是 cargo 从 `deps/flappy_bird-<hash>` 拷贝并**重命名成带连字符**的 `target/debug/flappy-bird`；其 `.dSYM` 内部 DWARF 文件仍叫 `flappy_bird-<hash>`，而 libbacktrace 按 basename 找 `.../DWARF/flappy-bird` → 找不到 → 栈全 `[error]`。→ **直接运行 `deps/` 下的产物**（basename 与其 `.dSYM` 内部文件一致），别用 `cargo run`。若坚持用 `cargo run`，可手动补个软链：`ln -sf flappy_bird-<hash> target/debug/flappy-bird.dSYM/Contents/Resources/DWARF/flappy-bird`。
- **符号 demangle**：`tracy-client` 开了 `demangle` feature，让内置 C 客户端调用 `___tracy_demangle` 把栈帧符号还原成可读 Rust 名（否则显示 `_ZN…`/`_RNv…` 原始 mangling）。**光开 feature 不够**——该符号必须由 Rust 侧提供，故 `vibe2d/src/lib.rs` 在 `profiling` 下调了一次 `tracy_client::register_demangler!()`（用 `rustc_demangle`）。不注册就会 `____tracy_demangle` 链接缺失。`vibe2d` 被链进每个 example，注册一次即可覆盖全部。

Feature 级联：
- `profiling`：游戏 crate → `vibe2d/profiling` → `vibe_platform/profiling` + `vibe_render/profiling`（+ `vibe2d` 的 `tracing-tracy`/`tracy-client`）
- `profiling-callstacks`：游戏 crate → `vibe2d/profiling-callstacks` → 各子 crate 的 `profiling-callstacks`（自身 super-set 了 `profiling`）

| Crate | `profiling` feature 含义 |
|-------|------------------------|
| `vibe2d` | 挂载 `TracyLayer` + `draw` zone |
| `vibe_platform` | 帧标记 + `update`/`render` zone |
| `vibe_render` | `gpu_submit` zone |
| 游戏 crate | 级联开启 `vibe2d/profiling` |

`profiling-callstacks` 在每个 crate 内 super-set 对应的 `profiling`，仅把 `zone!` 从 `span!(name)` 切换成 `span!(name, 32)`。

## 线程模型

```
┌─────────────────────────┐     ┌──────────────────────┐
│  主线程                  │     │  VDP 线程（tokio）     │
│  winit 事件循环          │     │  WebSocket :9229      │
│  ├── 输入处理            │     │  JSON-RPC 解析        │
│  ├── VDP try_recv() ◄───┼─────┤                      │
│  ├── game.update()      │     │  recv_timeout(5s)     │
│  ├── game.draw()        │     │                      │
│  ├── GPU 渲染 ──────────┼─────┤                      │
│  └── VDP send() ────────┼────►│  发送 JSON 响应       │
└─────────────────────────┘     └──────────────────────┘
```

通信方式：双向 `std::sync::mpsc` channel。游戏线程不使用 async。

## 操作指南：常见任务

### 创建新游戏

1. 创建 `examples/my-game/Cargo.toml`：
   ```toml
   [package]
   name = "my-game"
   version.workspace = true
   edition.workspace = true

   [features]
   default = ["vdp"]
   vdp = ["vibe2d/vdp", "dep:serde_json", "dep:serde"]

   [dependencies]
   vibe2d = { workspace = true }
   serde_json = { workspace = true, optional = true }
   serde = { workspace = true, optional = true }  # derive inspect 快照 / typed params
   ```
2. 创建 `examples/my-game/game.yaml`，配置窗口/资源/输入
3. 创建 `examples/my-game/src/main.rs`，实现 `Game` trait
4. 在根 `Cargo.toml` 的 workspace `members` 中添加 `"examples/my-game"`
5. 运行：`cargo run -p my-game`

### 添加新引擎功能/资源

1. 如果是新 crate，在 `crates/` 下创建，添加到 workspace `Cargo.toml`
2. 在 `crates/vibe2d/Cargo.toml` 中添加依赖
3. 在 `Context` 中添加字段（`crates/vibe2d/src/context.rs`）
4. 在 `GameBridge` 中添加字段（`crates/vibe2d/src/lib.rs`）
5. 在**四个** take/swap 位置都包含该字段：`on_init()`、`on_update()` 的
   **stepAndInspect 快进循环**、`on_update()` 的常规路径、`on_render()`。
   漏掉快进那一处不会报错，但 VDP `stepAndInspect` 会静默丢弃该字段的改动
6. 如果是用户可见的 API，在 `prelude` 中重新导出（`crates/vibe2d/src/lib.rs`）

### 添加新 VDP 方法

**引擎级别**（所有游戏通用）：在 `crates/vibe2d/src/lib.rs` 的 `GameBridge::handle_vdp_request()` 中添加 match 分支。

**游戏级别**（特定游戏）：在游戏结构体上实现 `inspect()` / `handle_vdp()`。示例见 [docs/api.md](docs/api.md#实现自定义-vdp-方法)。用下面的 derive + 声明宏写法（游戏规模变大时避免手抠 JSON）。

**`inspect` —— 用 `#[derive(Serialize)]` 快照**：不要手写 `serde_json::json!({...})` 镜像每个字段，而是定义一个（或几个）门控在 `vdp` feature 下的快照 struct，把要暴露的状态填进去再 `serde_json::to_value`：

```rust
#[cfg(feature = "vdp")]
#[derive(serde::Serialize)]
struct MyInspect<'a> {
    state: &'a GameState,   // enum 上加 #[cfg_attr(feature="vdp", derive(Serialize))]
    score: u32,             //          + #[serde(rename_all = "snake_case")]
    player: PlayerView,     // 嵌套结构用独立的 *View 快照 struct
}

#[cfg(feature = "vdp")]
fn inspect(&self) -> serde_json::Value {
    let view = MyInspect { state: &self.state, score: self.score, player: PlayerView { /* … */ } };
    serde_json::to_value(&view).unwrap_or(serde_json::Value::Null)
}
```

- 纹理句柄等不可序列化字段用 `#[serde(skip)]`；键名不一致的字段用 `#[serde(rename = "...")]`。
- 若游戏状态里有外部/不可序列化类型（`AoiWorld`、glam `Vec2`、`Arc<HashMap>` 等），一律用独立快照 struct 精选子集，**不要**在游戏主 struct 上整体 derive。参考 `examples/aoi-demo`。

**`handle_vdp` —— 用 `#[vibe2d::vdp::vdp_methods]` 声明宏**：给方法体加 typed 入参 struct（`#[derive(Deserialize)]`），宏自动生成 `dispatch_vdp()` 分发；`handle_vdp` 退化成一行转发器（还可先转发命名空间，如 aoi-demo 的 `aoi.*`）：

```rust
#[cfg(feature = "vdp")]
#[derive(serde::Deserialize)]
struct SetScore { score: Option<u32>, level: Option<u32> }

#[cfg(feature = "vdp")]
#[vibe2d::vdp::vdp_methods]
impl MyGame {
    #[vdp("game.reset")]                                  // 无参：fn(&mut self)
    fn vdp_reset(&mut self) -> Result<serde_json::Value, String> { /* … */ }

    #[vdp("game.setScore")]                               // 带参：fn(&mut self, p: P)，P: Deserialize
    fn vdp_set_score(&mut self, p: SetScore) -> Result<serde_json::Value, String> { /* … */ }
}

#[cfg(feature = "vdp")]
fn handle_vdp(&mut self, method: &str, params: &serde_json::Value)
    -> Result<serde_json::Value, String>
{
    // 可选：先把某命名空间整体转发出去
    // if method.starts_with("aoi.") { return self.aoi.handle_vdp(method, params); }
    self.dispatch_vdp(method, params)
        .unwrap_or_else(|| Err(format!("Unknown method: {}", method)))
}
```

- 宏识别每个方法上的 `#[vdp("namespace.method")]`，命中时用 `from_params` 反序列化入参、`to_result` 序列化返回值；未命中返回 `None`（便于 fallback / 命名空间转发）。
- 返回值可以是任意 `Serialize` 类型；沿用现有响应形状最省事的是直接返回 `serde_json::json!({...})`。
- 底层 helper `vibe2d::vdp::{from_params, to_result}` 也可手动调用（宏之外的场景）。
- 参考实现：`examples/mari0`（最全）、`examples/tetris`、`examples/flappy-bird`、`examples/aoi-demo`。

### 添加新 UI 组件

1. 在 `crates/vibe_ui/src/context.rs` 的 `UiContext` 中添加组件方法
2. 如果有持久状态，在 `crates/vibe_ui/src/state.rs` 的 `UiState` 中添加字段
3. 如果需要 VDP 支持，在 `crates/vibe_ui/src/vdp.rs` 中添加 `VdpUiAction` 变体
4. 在 `GameBridge::handle_vdp_request()` 中添加 `"ui.*"` 下的 VDP 方法路由
5. 为 `ui.listWidgets` 添加 `WidgetSnapshot` 序列化

### 添加新资源类型

1. 在 `crates/vibe_asset/src/lib.rs`（`AssetManager`）中添加加载逻辑
2. 在 `crates/vibe2d/src/config.rs`（`AssetsConfig`）中添加配置字段
3. 在 `crates/vibe2d/src/lib.rs` 的 `GameBridge::on_init()` 中添加加载调用

### 使用自定义 Shader（片段着色器）

引擎支持 Love2D 风格的**自定义片段 shader**（完整说明见 [docs/shader.md](docs/shader.md)）：

1. 在 `Game::new`（拿得到 `&Renderer`）里 `renderer.create_fragment_shader(label, wgsl) -> Result<ShaderId>`。
   游戏只写 `@fragment fn fs_main`；顶点阶段、`t_texture`/`t_sampler`、`uniforms`（含自动推进的
   `time` + 两个 `vec4` 槽 `params`/`params2`）由 `shader_common.wgsl` preamble 前置拼接提供。
2. 在 `Game::draw` 里用 `Screen`：`set_shader(id)` 选中、`set_shader_uniforms(id, ShaderUniforms::new().with_params([..]))`
   喂参、`clear_shader()` / `on_shader(id, |s| {..})` 切回内置管线。
3. **批处理约束**：`shader_id` 与 `texture_id`、`clip` 一样是断批 key —— 只在 shader 真正切换时
   多一次 `set_pipeline`。给一批连续 sprite 用同一个 shader 才不会打散 batch。
4. 新增/修改 shader 类型时：`DrawCommand`（`renderer.rs`）、`compute_batches` 断批逻辑、
   `shader_common.wgsl` 的 uniform 布局三者必须同步（`vibe_render` 有内存布局单测锁定）。
5. 非法 WGSL 在**原生**平台经 wgpu error scope 返回 `Err`（不 panic）；wasm 上落到浏览器 error handler。
6. 用 `Renderer::create_render_target` 分配可复用的离屏纹理，再用 `Screen::on_render_target`
   和 `draw_render_target` 分别绘制和采样。需要处理完整画面时，每帧在 `Game::draw` 中调用
   `Screen::set_postprocess_shader`，shader 的纹理输入包含游戏和 UI。

参考实现：`examples/shader-demo`（等离子背景 + ripple 弹跳球 + 内置 HUD 共存），及其 VDP
端到端测试 `examples/shader-demo/tests/vdp_shader.rs`（截图读像素断言自定义管线真的渲染）。

### 字体与 CJK / IME

引擎本身**不内置任何字体**，游戏自己在 `assets/fonts/` 下提供 TTF/OTF 文件并在 `game.yaml` 中以 `"路径:字号"` 注册。

字体 atlas 是**懒加载** + **ASCII 自动预热**：

- `Renderer::load_font()`（被 `AssetManager::load_fonts` 调用）创建 atlas 后立即栅格化可打印 ASCII（`0x20..=0x7E`），所以**英文/数字/标点开箱即用**，无需 `prepare_text`。
- CJK / Emoji / 其他非 ASCII 字符**仍然是 lazy 的**：游戏必须在 `update()` / `update_ui()` 中显式调用 `ctx.prepare_text(font_name, text)`，把本帧将要绘制的所有字符（消息列表、TextInput buffer、IME preedit 等的并集）声明出来。
- 缺字（未 prepare 的字符）渲染为空白，cursor advance 退化为半字号宽，**不会 panic**。
- atlas 满了会自动翻倍（256 → 4096），重新栅格化所有已缓存字形。
- 字体的覆盖范围决定能渲染什么：把中文丢给只含 ASCII 的英文字体仍然会得到空白（fontdue 找不到 glyph）。需要中文的 widget 必须使用覆盖了 CJK 的字体（如思源黑体）。

**`prepare_text` 的调度模型**：
- 游戏代码调 `ctx.prepare_text(font_name, text)` —— 这是个**纯排队**操作，不做任何 GPU 工作（`update` 阶段拿不到 `Renderer`）。
- `GameBridge` 在 `on_render` 开头一次性 flush 队列，调用 `Renderer::prepare_text` 完成栅格化和 atlas 上传，然后才执行游戏的 `draw()` 和 UI 缓存的 draw command。
- **后果**：某个字符**首次出现的那一帧**，`text_width` 用 fallback advance（`size * 0.5`）—— 下一帧字形已缓存，测量精确。CJK 实际 advance ≈ `size * 1.0`，会有一帧的视觉抖动，仅在该字符首次出现时发生一次。

**架构边界**：
- `vibe_render::Renderer` 拥有 `device` / `queue` / `texture_bind_group_layout`（包在 `Arc` 里），并对外提供 `load_texture` / `load_font` / `prepare_text` 三个高层 GPU 操作。
- `vibe_asset::AssetManager` **不依赖 wgpu**，只持有已上传的 `Texture` / `Font` 句柄和名称索引；GPU 操作全部委托给 `Renderer` 的高层 API。
- 这意味着新加资源类型时，"如何上传到 GPU"放在 `vibe_render`，"如何按名字查找"放在 `vibe_asset`，不要把 wgpu 类型泄漏到 asset 层。

**桌面 IME**：平台层（`vibe_platform::desktop`）调用 `window.set_ime_allowed(true)` 并把 winit 的 `WindowEvent::Ime` 转发到 `InputState::on_ime_commit` / `on_ime_preedit`。`vibe_ui::TextInput` 自动处理 IME commit（整段插入）和 preedit（带下划线的浮层显示，不写入 buffer）。游戏代码无需感知 IME 协议，只需保证 TextInput 用的字体覆盖了用户语言，并在 update 阶段把 buffer 内容 + `input.ime_preedit().map(|p| &p.text)` 一起 prepare。参考 `examples/ui/src/main.rs::update`。

### 为游戏编写测试

Vibe2D 分两层：

- **引擎层**：每个 crate 在 `#[cfg(test)] mod tests` 中写纯逻辑单元测试（无 GPU/窗口依赖），覆盖 `InputState`、`UiState`、`VdpResponse` 序列化、`GameConfig` 解析等。引擎本身**不写**针对具体游戏的集成测试——这是 example 自己的职责。
- **游戏层**：example 通过 `vibe_test` 工具库写 VDP 端到端集成测试，验证自己的业务功能（按钮点击、游戏状态转移、计分逻辑等）。

新游戏接入 Rust 集成测试的步骤：

1. 在游戏 `Cargo.toml` 中加入 dev-dependencies：
   ```toml
   [dev-dependencies]
   vibe_test = { workspace = true, features = ["vdp"] }
   tokio = { workspace = true, features = ["rt-multi-thread", "macros", "time"] }
   anyhow.workspace = true
   serde_json.workspace = true
   ```
2. 确保 `game.yaml` 中 `debug.vdp.enabled: true`，并使用**独立端口**避免与其他 example 冲突
   （ui-demo=9230、aoi-demo=9232、gamepad-tester=9233、shader-demo=9234、platformer=9235；flappy-bird / tetris / mari0 目前
   都用 9229，串行跑测试时才没暴露成问题）。
3. 在 `examples/<game>/tests/<name>.rs` 中写 `#[tokio::test(flavor = "multi_thread")] #[ignore]` 测试，用 `vibe_test::GameHarness::launch("<game>", <port>)` 启动进程并拿到一个带 VDP 客户端的 harness。
   **断言依赖某个 feature 的状态时，用 `LaunchOptions` 把 feature 集钉死**，
   否则测试会受开发机环境影响：
   ```rust
   GameHarness::launch_with(
       LaunchOptions::new("my-game", 9233)
           .without_default_features()
           .with_features(&["vdp"]),
   ).await?
   ```
   典型例子是手柄：`gamepad` 开着时，插在开发机上的真实手柄会在启动时被枚举进来，
   把 `pad_count == 1` 这类断言顶成 2（详见 [docs/vdp.md](docs/vdp.md) 的「模拟手柄与真实手柄会撞 id」）。
4. 运行：`cargo test -p <game> -- --ignored --test-threads=1`（必须串行，因为 harness 占用固定 VDP 端口）。

参考样例见 `examples/ui/tests/vdp_ui.rs`。

GameHarness 默认无窗口运行，截图按需离屏渲染。确实需要上屏的测试用
`LaunchOptions::with_window()`。两种模式都需要 wgpu adapter，headless 可以用软件后端。
设置 `VIBE_TEST_CHILD_LOG_DIR` 可将每个子进程的输出保存为独立日志。
Linux CI 在 lavapipe 上跑 headless UI 和截图测试，失败时上传日志。

**注意事项**：
- `vibe_test` 是 **dev-dependency** —— `cargo build --release` **不会**把它编译进发布产物。
- `#[ignore]` 是刻意的——集成测试会冷启动 `cargo run -p <game>`，耗时长，不适合放在默认 `cargo test` 管线里。
- `GameHarness::step_and_wait(n)` 要优先于裸 `step(n)` —— `engine.step` 是非阻塞的，不等就发下一条 RPC 容易产生时序 race。
- Python 脚本（`examples/*/tests/*.py`）定位不同：Rust 测试是 **CI 门禁**（硬断言 + 退出码），Python 是 **交互探索 / LLM autopilot 演示**。两者互补，不要互相替代。

## 代码风格

### Rust 约定

- **Edition 2024** — 使用最新的 Rust 惯用法
- **引擎代码禁止 `unwrap()`** — 使用 `anyhow::Result`、`Option::map` 或显式错误处理
- **示例游戏中可以使用 `unwrap()`** — 为了简洁
- **使用描述性命名** — `scroll_offset` 而非 `so`，`pending_screenshot` 而非 `ps`
- **扁平控制流** — 提前返回、守卫子句，避免深层嵌套
- **注释解释"为什么"，而非"是什么"** — 代码应该是自文档化的

### 架构规则

- **引擎 crate 不依赖游戏代码** — 依赖方向是单向的
- **`vibe2d` 不依赖 `vibe_platform`** — 平台层通过 `PlatformCallbacks` 调用引擎
- **所有坐标使用虚拟分辨率** — 而非物理窗口像素
- **VDP 代码始终使用 `#[cfg(feature = "vdp")]` 门控** — 剥离后零开销
- **UI 通过 sprite batch 渲染** — 无单独的渲染管线；矩形使用 1×1 白色像素纹理 + 颜色着色

### 测试与验证（硬性要求）

**在交付任何代码修改前，必须跑通受影响范围的测试。** 这是非协商项，不是「有余力就做」。

最小自证路径（按作用范围选一组执行）：

| 改动范围 | 必须跑通的命令 |
|---------|---------------|
| 修改某个引擎 crate（如 `vibe_ui`、`vibe_input`） | `cargo test -p <crate>` |
| 修改 `vibe2d` 核心 / `GameBridge` / VDP 路由 | `cargo test -p vibe2d` + `cargo test -p ui-demo -- --ignored --test-threads=1` |
| 修改 `vibe_test` 工具库 | `cargo test -p vibe_test` + 至少一个使用它的 example 的集成测试 |
| 修改某个 example（如 `ui-demo`） | `cargo test -p <example> -- --ignored --test-threads=1` |
| 涉及 feature 门控或 workspace 结构变动 | 额外跑 `cargo build --no-default-features` 确认剥离路径能编译 |
| 无法判断影响范围 | 兜底：`cargo test --workspace` + `cargo test -p ui-demo -- --ignored --test-threads=1` |

规则细则：

- **测试失败 = 任务未完成**。不允许「代码写完了，测试没跑」或「编译通过就算完」。
- **不准通过删减/注释/放宽断言来让测试变绿**。如果断言确实算错了（例如 `examples/ui/tests/vdp_ui.rs` 里曾经漏算 `padding*2`），修正断言时必须在注释中说明「为什么旧断言错了」，而不是偷偷改数字。
- **不要引入新的 `#[ignore]` 来规避失败**。`#[ignore]` 只用于"需要真实窗口/GPU 的 VDP 集成测试"这一类本来就不适合默认跑的场景。
- **不要提交只跑了 `cargo check` / `cargo build` 就声称「完成」的改动**——这两个命令只验证类型，不验证行为。
- **手动编辑代码（尤其是 clippy 修复）后，必须再跑一次 `cargo fmt --all`**。clippy 建议的改写常常改变行长度，rustfmt 会重新选择换行点，仅看「编辑后肉眼像是格式化好的」不算数，CI 的 `cargo fmt --all -- --check` 才是唯一标准。
- **本地无法跑窗口/GPU 测试时**（比如纯 headless CI），至少跑所有单元测试 + `cargo test -p ui-demo --no-run` 保证集成测试编译通过，并在回复中显式说明「哪些测试因环境限制未跑」。
- **修复 bug 前应当有一条复现该 bug 的测试**；修复后这条测试从 red 变 green。如果原有测试覆盖不到这个 bug，补一条再修。

**反模式**（一旦出现立即回退）：

- 「编译通过了所以应该没问题」
- 「这个测试本来就是 flaky 的，忽略」
- 「改动很小，不用跑测试」
- 「用户没要求跑测试」 — 这条规则就是用户的要求

### 命名规范

| 类别 | 规范 | 示例 |
|------|------|------|
| Crate | `snake_case` | `vibe_render`、`vibe_input` |
| 结构体 | `PascalCase` | `GameBridge`、`DrawCommand` |
| 函数 | `snake_case` | `draw_sprite_tinted`、`is_action_just_pressed` |
| 常量 | `UPPER_SNAKE_CASE` | `PIPE_GAP`、`GRAVITY` |
| 配置键（YAML） | `snake_case` | `virtual_resolution`、`mouse_buttons` |
| VDP 方法 | `namespace.camelCase` | `engine.pause`、`game.setState`、`ui.scrollToBottom` |
| 纹理/字体名称 | `snake_case` | `"background"`、`"score"` |
| 组件 ID | `snake_case` | `"retry_btn"`、`"chat_input"` |

## 构建与运行

```bash
# 构建整个 workspace
cargo build

# 运行示例游戏
cargo run -p flappy-bird
cargo run -p tetris

# 不包含 VDP 的发布构建
cargo build --no-default-features --release

# 运行 CLI 工具
cargo run -p vibe-cli -- inspect
cargo run -p vibe-cli -- rpc engine.info
cargo run -p vibe-cli -- screenshot -o capture.png
```

## VDP（Vibe Debug Protocol）

VDP 是基于 WebSocket + JSON-RPC 2.0 的运行时调试协议（`ws://127.0.0.1:9229`）。完整方法列表、参数格式和使用示例见 [docs/api.md](docs/api.md#vdpvibe-debug-protocol)，协议规范见 [docs/vdp.md](docs/vdp.md)。

## 建议阅读顺序

首次接触本代码库时，建议按以下顺序阅读：

1. **`crates/vibe2d/src/game.rs`** — `Game` trait（整个用户面向的 API）
2. **`crates/vibe2d/src/context.rs`** — `Context` 结构体
3. **`crates/vibe2d/src/screen.rs`** — `Screen` 绘制 API
4. **`crates/vibe2d/src/lib.rs`** — `run()`、`GameBridge`、帧生命周期、VDP 路由
5. **`examples/flappy-bird/src/main.rs`** — 完整游戏示例
6. **`examples/flappy-bird/game.yaml`** — 配置文件示例
7. **`docs/architecture.md`** — 完整架构文档

## 文档同步规则

修改代码时，如果涉及以下内容，**必须同步更新对应文档**：

| 修改内容 | 需更新的文档 |
|----------|-------------|
| `Game` trait 签名或方法 | `docs/api.md`（Game Trait 章节） |
| `Context`、`Screen` 的字段或方法 | `docs/api.md`（Context / Screen 章节） |
| `InputState` 的公开方法 | `docs/api.md`（InputState 章节） |
| `game.yaml` 配置字段 | `docs/api.md`（game.yaml 章节） |
| VDP 新增/修改/删除方法 | `docs/api.md`（VDP 章节）+ `docs/vdp.md` + `skills/vdp.md` |
| UI 组件新增/修改 | `docs/api.md`（UI 系统章节）+ `docs/ui.md` |
| AOI（`vibe_aoi`）API 或后端变更 | `docs/api.md`（AOI 章节）+ `docs/aoi.md`（设计文档） |
| 自定义 Shader API / `shader_common.wgsl` uniform 布局变更 | `docs/shader.md` + `AGENTS.md`（使用自定义 Shader 一节） |
| 新增 crate 或改变 crate 依赖关系 | `AGENTS.md`（仓库结构 / Crate 依赖关系） |
| 新增设计模式或架构变更 | `AGENTS.md`（关键设计模式）+ `docs/architecture.md` |
| 新增示例游戏 | `AGENTS.md`（仓库结构） |

**原则**：API 的详细用法维护在 `docs/api.md`，架构规则和开发指南维护在 `AGENTS.md`。两者各司其职，避免重复。

## 常见陷阱与注意事项

- **`draw()` 的签名是 `&self`** — 不能在 `draw()` 中修改游戏状态。所有状态修改在 `update()` 中进行。UI 构建在 `update_ui()` 中完成，而非 `draw()`。
- **虚拟坐标 vs 物理坐标** — 所有游戏代码使用虚拟坐标（如 512×288）。不要使用物理窗口像素。鼠标坐标由引擎自动转换。
- **字体配置格式** — YAML 中字体使用 `"路径:字号"` 格式：`"assets/fonts/font.ttf:32"`。引擎不内置字体；ASCII 字符在 `load_font` 时自动预热，CJK 等需要游戏在 update 阶段用 `ctx.prepare_text(font_name, text)` 触发 lazy 栅格化（实际 GPU 工作在 `on_render` 开头统一 flush）。
- **IME / 中文输入** — TextInput 默认开启 IME（macOS/Win/Linux）。游戏代码不需要做任何额外工作就能接收 IME commit；只需要保证当前焦点 TextInput 用的字体覆盖了用户语言（如中文用户用思源黑体），并在 update 阶段把 buffer 内容 + `input.ime_preedit().map(|p| p.text)` 一起 prepare。
- **`vibe_asset` 不依赖 wgpu** — asset 层只管"名称→ID 索引"和"已上传句柄的容器"。所有 GPU 操作（解码、上传、字形栅格化）都通过 `Renderer::load_texture` / `load_font` / `prepare_text` 这三个高层方法完成。新增资源类型时不要在 `vibe_asset` 里 `use wgpu`。
- **纹理名称必须匹配** — `ctx.assets.texture_id("player")` 查找的是 `game.yaml` 中 `assets.textures` 部分声明的名称。
- **动态纹理（程序化生成）—— 游戏自管，引擎不预置** — 引擎不再内置任何纹理。需要 1×1 白像素、抗锯齿圆、圆环、渐变等程序化纹理时，**游戏在 `Game::new(ctx, renderer)` 里显式创建并注册**：

  ```rust
  fn new(ctx: &mut Context, renderer: &Renderer) -> Self {
      // 工厂方法都在 Renderer 上，纯 GPU 上传，不依赖资产文件。
      let white = ctx.assets.register_texture(
          "my_white",
          renderer.create_white_pixel_texture(),
      );
      let disc = ctx.assets.register_texture(
          "my_circle",
          renderer.create_filled_circle_texture("my_circle", 256),
      );
      let ring = ctx.assets.register_texture(
          "my_ring",
          renderer.create_ring_texture("my_ring", 256, 0.08),
      );
      // 把 TextureId 存进游戏结构体，draw 时直接用。
      Self { white, disc, ring, /* … */ }
  }
  ```

  - 工厂 API：`Renderer::create_white_pixel_texture` / `create_filled_circle_texture` / `create_ring_texture` / `create_rgba_texture`（任意 RGBA 像素缓冲）
  - `Screen::draw_circle(texture, cx, cy, r, color)` / `draw_circle_outline(texture, ...)` 都需要游戏传入自己注册的圆纹理 `TextureId`
  - `vibe_ui` 走完全相同的路径自管自己的 1×1 白像素：在 `UiState::init(renderer, assets)`（引擎在 `on_init` 自动调用，发生在 `Game::new` 之前）里调 `Renderer::create_white_pixel_texture` + `AssetManager::register_texture`，`UiContext` 直接从 `UiState.white_texture_id` 读取——**没有"框架内置纹理"这个分类**，UI 只是另一个使用动态纹理 API 的客户端
  - 注册名是普通的字符串 key，与 `game.yaml` 加载的纹理同共享 `AssetManager` 命名空间。`vibe_ui` 内部用 `__vibe_ui_white` 作为 debug label 避免和游戏纹理同名碰撞，但游戏代码**不应该按这个名字查**（UI 不暴露这个 ID 给游戏）
  - 纹理只需要建一次（`Game::new` 里），不要每帧重建。把返回的 `TextureId` 存进游戏结构体即可
- **VDP `handle_vdp()` 兜底分支** — 始终以 `_ => Err(format!("Unknown method: {}", method))` 结尾，避免静默吞掉未知方法。
- **Feature 门控** — 任何涉及 `serde_json`、`vibe_debug`、`inspect()` 或 `handle_vdp()` 的代码都必须使用 `#[cfg(feature = "vdp")]`。
- **交付前必须跑测试** — 详见上面的《测试与验证》小节。改完代码不跑测试就交付属于未完成任务。
