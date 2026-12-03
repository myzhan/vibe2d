# VDP (Vibe Debug Protocol) 协议规范

版本：0.2.0

## 概述

VDP 是 Vibe2D 引擎的调试协议，基于 **WebSocket + JSON-RPC 2.0**，允许外部工具（CLI、AI agent、测试脚本）在运行时查询和修改游戏状态。设计灵感来自 Chrome DevTools Protocol。

## Feature Flag

VDP 通过 Cargo feature flag 控制编译。默认启用，可在发布构建中关闭以剥离所有 VDP 代码：

```bash
# 默认（VDP 启用）
cargo build -p flappy-bird

# 关闭 VDP
cargo build -p flappy-bird --no-default-features
```

相关 feature：
- `vibe2d` crate: `vdp` feature（默认启用），控制 `vibe_debug` 和 `serde_json` 依赖
- 游戏 crate: `vdp` feature 级联启用 `vibe2d/vdp`

## 连接

- **传输层**: WebSocket
- **默认地址**: `ws://127.0.0.1:9229`
- **连接模型**: 单连接（一次只接受一个客户端）

### 桌面端

游戏进程内嵌 WebSocket 服务器，工具直接连接到游戏进程。

### Web 端 (WASM)

浏览器游戏无法启动服务端，通过 VDP Relay 中继。工具和游戏都以客户端身份连接到 relay（详见「架构 - Web 端」一节）。

### 配置

在 `game.yaml` 中启用和配置 VDP：

```yaml
debug:
  vdp:
    enabled: true
    port: 9229       # 可选，默认 9229（桌面端为服务端口，Web 端为 relay 目标端口）
```

## 消息格式

### 请求

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "engine.info",
  "params": {}
}
```

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `jsonrpc` | string | 是 | 固定 `"2.0"` |
| `id` | number/string | 是 | 请求标识符，响应中原样返回 |
| `method` | string | 是 | 方法名 |
| `params` | object | 否 | 方法参数，默认 `{}` |

### 成功响应

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": { ... }
}
```

### 错误响应

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "error": {
    "code": -32601,
    "message": "Method not found: foo.bar"
  }
}
```

### 错误码

| 错误码 | 含义 |
|--------|------|
| `-32700` | 解析错误（无效 JSON） |
| `-32602` | 无效参数（未知 device/action/key 等） |
| `-32601` | 方法不存在 |
| `-32000` | 服务端错误 / 超时（5 秒） |

---

## 内置方法

以下方法由引擎内部实现，所有游戏通用。

### `engine.info`

查询引擎版本、虚拟分辨率和 headless 状态。

**参数**: 无

**响应**:

```json
{
  "engine": "vibe2d",
  "version": "0.1.0",
  "virtual_width": 512.0,
  "virtual_height": 288.0,
  "headless": false
}
```

---

### `engine.pause`

暂停游戏循环。暂停时 `game.update()` 不执行，但 VDP 请求仍可处理，渲染仍进行（截图可用）。

**参数**: 无

**响应**:

```json
{
  "paused": true,
  "frame_count": 1234
}
```

---

### `engine.resume`

恢复游戏循环。恢复后首帧 dt 会被钳制为 1/60s 以避免时间跳跃。

**参数**: 无

**响应**:

```json
{
  "paused": false,
  "frame_count": 1234
}
```

---

### `engine.step`

在暂停状态下精确步进指定帧数。每帧使用固定 dt = 1/60s。步进完成后自动保持暂停。

**前提**: 必须已暂停，否则返回错误。

**参数**:

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `frames` | integer | 否 | 步进帧数，默认 1，最小 1 |

**响应**:

```json
{
  "frames": 5,
  "frame_count": 1234
}
```

**错误**: 未暂停时返回 `-32000 "Game is not paused"`

---

### `engine.getTime`

查询引擎时间和状态信息。

**参数**: 无

**响应**:

```json
{
  "frame_count": 1234,
  "elapsed_time": 20.567,
  "dt": 0.01667,
  "paused": false,
  "step_frames_remaining": 0
}
```

| 字段 | 类型 | 说明 |
|------|------|------|
| `frame_count` | integer | 累计游戏帧数 |
| `elapsed_time` | float | 累计游戏时间（秒） |
| `dt` | float | 上一帧原始 dt（用于 FPS 计算） |
| `paused` | bool | 是否暂停 |
| `step_frames_remaining` | integer | 剩余步进帧数 |

---

### `engine.simulateInput`

模拟输入事件注入。通过 `device` 字段区分设备类型，支持键盘、鼠标和手柄。

输入在下一次 `game.update()` 执行时生效。暂停时入队的输入会在下一次 step 时注入。

#### 键盘输入

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `device` | string | 否 | 固定 `"keyboard"`（默认值，可省略） |
| `action` | string | 是 | `"press"` / `"release"` / `"tap"` |
| `key` | string | 是 | 键名 |

`tap` = 按下后下一帧自动释放，触发 `just_pressed`。

**支持的键名**: `Space`, `Enter`, `Escape`, `Up`, `Down`, `Left`, `Right`, `A`-`D`, `W`, `S`

**示例**:

```json
{"device": "keyboard", "action": "tap", "key": "Space"}
```

#### 鼠标输入

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `device` | string | 是 | 固定 `"mouse"` |
| `action` | string | 是 | `"move"` / `"press"` / `"release"` / `"click"` |
| `x`, `y` | float | move 时必填 | 虚拟坐标 |
| `button` | string | press/release/click 时必填 | `"Left"` / `"Right"` / `"Middle"` |

`click` = 按下后下一帧自动释放（等价于键盘的 `tap`）。

**示例**:

```json
{"device": "mouse", "action": "move", "x": 100.0, "y": 50.0}
{"device": "mouse", "action": "click", "button": "Left"}
```

#### 手柄输入

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `device` | string | 是 | 固定 `"gamepad"` |
| `action` | string | 是 | `"press"` / `"release"` / `"tap"` / `"value"` / `"axis"` / `"connect"` / `"disconnect"` |
| `pad` | integer | 否 | 手柄序号，**默认 `0`** |
| `button` | string | press/release/tap/value 时必填 | 位置名或别名，见 [api.md 的按键命名表](api.md#按键命名) |
| `axis` | string | axis 时必填 | `"LeftStickX"` / `"LeftStickY"` / `"RightStickX"` / `"RightStickY"` |
| `value` | float | value/axis 时必填 | axis 为 −1.0..1.0；value 为 0.0..1.0 |
| `name` | string | 否 | connect 时的显示名，默认 `"Virtual Gamepad"` |

`tap` = 按下后下一帧自动释放（等价于键盘的 `tap`）。

**不需要先 connect**：`press` / `axis` / `value` 会自动创建该手柄并标记为已连接，
所以简单脚本可以直接按键。`connect` 的作用是设置**名字**（并覆盖连接事件路径），
`disconnect` 则用于验证断开时的状态清理。

`value` 只更新模拟量，**不会**伪造数字按下事件 —— 真实手柄上 gilrs 会另外发
`ButtonPressed`，两边都合成就会重复触发 `just_pressed`。

**示例**:

```json
{"device": "gamepad", "action": "connect", "pad": 0, "name": "Test Pad"}
{"device": "gamepad", "action": "press", "button": "South"}
{"device": "gamepad", "action": "tap", "button": "DPadLeft", "pad": 1}
{"device": "gamepad", "action": "value", "button": "RightTrigger", "value": 0.75}
{"device": "gamepad", "action": "axis", "axis": "LeftStickX", "value": -1.0}
{"device": "gamepad", "action": "disconnect", "pad": 0}
```

> 手柄模拟**不依赖 `gamepad` feature**：它直接写入 `InputState`，完全不经过 gilrs。
> 所以没有实体手柄（也没有 libudev）的机器照样能端到端测试整套手柄逻辑。

##### ⚠️ 模拟手柄与真实手柄会撞 id

模拟手柄和真实手柄共用同一套 `GamepadId` 空间。真实手柄通常从 0 开始编号，
而 `pad` 的默认值也是 0 —— **两者会写进同一个手柄条目**。

VDP 客户端**连接期间**真实输入被抑制，所以正常的集成测试（客户端全程连着）不受影响。
但 `vibe rpc` 是**每条命令连一次、发完就断**：断开瞬间真实输入恢复，静止手柄上报的
轴事件会把你刚模拟的值覆盖掉。表现就是「摇杆模拟了 0.9，一秒后自己变回 0」。

两个办法：
- 用一个真实手柄不会占用的序号，如 `"pad": 5`（诊断/手动调试时最省事）
- 写测试时把被测游戏用 `--no-default-features --features vdp` 起起来，
  彻底关掉 `gamepad`，真实手柄就不会被枚举进来。`vibe_test` 有现成支持：

  ```rust
  GameHarness::launch_with(
      LaunchOptions::new("my-game", 9233)
          .without_default_features()
          .with_features(&["vdp"]),
  ).await?
  ```

  `examples/gamepad/tests/vdp_gamepad.rs` 就是这么做的 —— 否则开发机上插着手柄时，
  `pad_count == 1` 这类断言会因为多枚举出一个真实手柄而失败。

#### 响应

```json
{"device": "keyboard", "action": "tap", "key": "Space", "queued": true}
{"device": "gamepad", "action": "press", "pad": 0, "button": "South", "queued": true}
```

---

### `game.inspect`

查询当前游戏状态快照。返回内容由游戏的 `Game::inspect()` trait 方法定义。

**参数**: 无

**响应**: 游戏自定义 JSON 结构

**错误**: 游戏未初始化时返回 `"Game not initialized"`

---

### `game.screenshot`

请求截图，截图在下一帧渲染时捕获并保存为 PNG。

**参数**:

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `path` | string | 否 | 输出路径，默认 `"screenshot.png"`（仅桌面端） |

**响应（桌面端）**:

```json
{
  "path": "/tmp/screenshot.png",
  "status": "queued"
}
```

**响应（Web 端）**:

```json
{
  "format": "png",
  "encoding": "base64",
  "data": "iVBORw0KGgo..."
}
```

**说明**:
- 桌面端：`status: "queued"` 表示截图已排队，将在下一帧渲染时写入文件
- Web 端：截图异步捕获，通过 GPU buffer readback 获取像素，编码为 PNG 后以 base64 返回
- 截图使用离屏纹理（RENDER_ATTACHMENT + COPY_SRC），不依赖 surface 纹理
- 输出分辨率为虚拟分辨率（如 512x288），PNG 格式
- `vibe screenshot` CLI 命令会自动检测响应格式：桌面端等待文件写入，Web 端解码 base64 并保存到本地

---

## 游戏自定义方法

游戏通过实现 `Game` trait 的 `handle_vdp()` 方法注册自定义 VDP 方法。方法名建议使用 `game.` 前缀。

### Game trait 接口

```rust
pub trait Game {
    /// 返回游戏状态快照（供 game.inspect 使用）
    #[cfg(feature = "vdp")]
    fn inspect(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// 处理自定义 VDP 方法
    #[cfg(feature = "vdp")]
    fn handle_vdp(
        &mut self,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        Err(format!("Unknown method: {}", method))
    }
}
```

### 方法路由顺序

1. 先匹配引擎内置方法（`engine.*`）
2. 再匹配游戏内置方法（`game.inspect`、`game.screenshot`）
3. 未匹配则转发到 `Game::handle_vdp()`
4. 仍未匹配则返回 `-32601 Method not found`

### 示例：Flappy Bird 自定义方法

#### `game.setBirdY`

设置小鸟 Y 坐标，可选重置速度。

**参数**:

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `y` | float | 是 | Y 坐标（0=顶部，正方向向下） |
| `vy` | float | 否 | 垂直速度，省略则不修改 |

**响应**:

```json
{
  "bird_y": 100.0,
  "bird_vy": 0.0
}
```

#### `game.setScore`

设置当前分数。

**参数**:

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `score` | integer | 是 | 分数值 |

**响应**:

```json
{
  "score": 42
}
```

#### `game.setState`

设置游戏状态机状态。

**参数**:

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `state` | string | 是 | 目标状态 |

**有效状态**: `"idle"`, `"countdown"`, `"playing"`, `"dead"`

**响应**:

```json
{
  "state": "playing"
}
```

**状态切换副作用**:

| 目标状态 | 副作用 |
|----------|--------|
| `idle` | 重置小鸟位置和速度 |
| `countdown` | 重置游戏（清管道、清分数）、启动 3 秒倒计时 |
| `playing` | 无 |
| `dead` | 若当前分数 > 最高分则更新最高分 |

#### `game.setPipes`

替换当前管道，用于在固定位置验证计分或碰撞。每个管道接受虚拟像素坐标
`x` 和缺口中心 `gap_y`，初始状态为未计分。返回 `{"count": N}`。

---

## 架构

### 桌面端线程模型

```
┌──────────────┐    mpsc channel    ┌──────────────┐
│  Game Thread  │ <──── request ──── │  VDP Server  │
│  (main loop)  │ ──── response ───> │  (tokio)     │
└──────────────┘                    └──────┬───────┘
                                           │ WebSocket
                                    ┌──────┴───────┐
                                    │   Client     │
                                    │ (CLI/Python) │
                                    └──────────────┘
```

- **VDP Server**: 独立线程，tokio single-threaded runtime
- **Game Thread**: 主线程，每帧通过 `try_recv()` 非阻塞收取请求
- **通信**: 双向 `std::sync::mpsc` channel
- **超时**: 服务端等待游戏线程响应最多 5 秒

### Web 端 (WASM) 架构

浏览器中的 WASM 游戏无法启动 WebSocket 服务器，因此通过 **VDP Relay** 中继服务实现调试：

```
┌──────────────┐         ┌───────────────────┐         ┌──────────────────┐
│  vibe-cli    │──ws ──► │  vdp-relay        │ ◄── ws──│  Browser/WASM    │
│  (tool)      │   /     │  (ws://host:9229) │    /game│  (game)          │
└──────────────┘         └───────────────────┘         └──────────────────┘
```

**工作流程**：

1. 启动 relay：`vibe vdp-relay --port 9229`
2. 浏览器游戏启动后自动连接到 `ws://<relay>/game`
3. 工具（vibe-cli rpc/inspect/Python 脚本）连接到 `ws://<relay>/`
4. Relay 将工具的 JSON-RPC 请求转发给游戏，游戏的响应转发回工具

**FIFO 调度**：Relay 按请求到达顺序排队，游戏按顺序处理并返回响应。每个请求有 5 秒超时。

**游戏端连接**：
- 游戏在 `game.yaml` 中配置 `debug.vdp.enabled: true` 即可
- 浏览器游戏自动推断 relay 地址为 `ws://<当前页面hostname>:9229/game`
- 可通过 URL 参数 `?vdp_relay=ws://host:port` 覆盖默认地址

**限制**：
- `game.screenshot` 在 Web 端通过 base64 返回图片数据（不写文件），响应时间取决于 GPU readback 速度
- 一次只允许一个游戏连接到 relay

### 每帧处理流程

```
RedrawRequested (平台层):
  ├─ [gamepad] 轮询 gilrs 事件 → InputState（在 on_update 之前）
  ├─ on_update(dt, &mut input):
  │    ├─ [VDP] auto-release 上帧 tap/click（键盘 + 鼠标 + 手柄）
  │    ├─ [VDP] process_vdp_requests()
  │    ├─ [VDP] 判断 will_update (paused? stepping?)
  │    ├─ [VDP] 若 will_update: 注入模拟输入到 InputState
  │    ├─ [VDP] 计算 effective_dt
  │    └─ 若 will_update: game.update(ctx, effective_dt, input)
  ├─ 渲染
  ├─ [gamepad] take_rumble_requests() → 播放 / 回收震动效果
  └─ input.begin_frame()   ← 清 just_* 并快照 prev_axes_raw
```

### 关键约束

- VDP 请求在 `game.update()` **之前**处理（每帧开头）
- **手柄事件必须在 `on_update` 之前排空**：`begin_frame()` 跑在上一帧的**末尾**，
  此时 `just_pressed` 已清空、`prev_axes_raw` 已快照，所以此刻取到的手柄输入
  本帧对 `game.update` 可见且边沿正确
- VDP 客户端连接时真实输入被抑制，但手柄队列**仍然照常排空后丢弃** ——
  否则 OS 事件队列会堆积，VDP 断开瞬间灌进一大把过期输入
- 暂停时渲染仍进行（截图可用）
- 模拟输入在 `game.update()` 执行前注入，暂停时入队等待 step
- 所有方法调用是**同步**的，阻塞当前帧
- 游戏线程无 async，不需要 tokio

---

## CLI 工具

`vibe` CLI 提供 VDP 的命令行接口。

### `vibe inspect`

```bash
vibe inspect [--addr ws://127.0.0.1:9229]
```

等价于调用 `game.inspect`，输出 pretty-printed JSON。

### `vibe rpc <method> [params]`

```bash
vibe rpc engine.info
vibe rpc engine.pause
vibe rpc engine.step '{"frames": 5}'
vibe rpc engine.simulateInput '{"action": "tap", "key": "Space"}'
vibe rpc game.setState '{"state": "idle"}'  --addr ws://127.0.0.1:9229
```

通用 RPC 调用，`params` 为 JSON 字符串，默认 `{}`。

### `vibe screenshot`

```bash
vibe screenshot [--output screenshot.png] [--addr ws://127.0.0.1:9229]
```

请求截图。桌面端等待文件写入完成；Web 端自动解码 base64 响应并保存到本地文件。

### `vibe scenario run`

```bash
cargo run -p vibe-cli -- scenario run examples/flappy-bird/tests/flap-and-score.yaml
```

在游戏的 Cargo workspace 中运行命令。场景文件接受 YAML 或 JSON，声明游戏的
`package`、与 `game.yaml` 一致的空闲 VDP `port`、可选的
`no_default_features` 和 `features`，以及按帧号递增的 `steps`。
并行运行场景时，每个游戏需配置不同的端口。
命令默认启动 headless 游戏并暂停，通过可选的 `setup` RPC 设置初始状态。启动到暂停之间
游戏可能已更新数帧，受初始状态影响的场景应通过 setup 显式设置相关状态和随机种子。
需要观察游戏窗口时传入 `--window`。

相对帧从 1 开始，每帧先输入、再以 1/60 秒步进、最后执行断言。输入使用
`engine.simulateInput` 的参数格式。需要在指定帧验证松开事件时，在对应帧显式安排
`release`，避免自动释放发生在两次步进请求之间。断言中的 `pointer` 是指向游戏快照的 JSON Pointer，
支持 `equals`、`less_than`、`greater_than`。例如
`expect: { op: less_than, value: 0 }` 可验证 `/bird/vy` 为负。
首次断言失败会返回非零退出码，输出帧号和实际值，并在
`target/vibe-scenarios` 保存截图。用 `--artifacts-dir` 选择目录。

场景使用 `engine.stepAndInspect` 快进。这个调用运行 `Game::update`，
组件交互依赖的 `Game::update_ui` 仍可通过普通 `engine.step` 测试。

### Headless 测试

`GameHarness::launch` 和默认的 `LaunchOptions` 启动无窗口的游戏进程。
用例需要验证上屏行为时调用 `LaunchOptions::new(package, port).with_window()`。
直接运行桌面游戏也可以设置 `VIBE2D_HEADLESS=1`。
`engine.info` 的 `headless` 字段表示当前模式。

Headless 循环以 60 Hz 驱动逻辑和 UI，按截图请求执行离屏绘制。
测试输入通过 VDP 注入。Headless 使用无输出设备的音频后端，仍会注册声音资源。
需要验证扬声器输出或音乐播放时序时，可以用上屏模式。
初始化纹理、字体和离屏截图仍需可用的 wgpu adapter，
可以使用硬件或软件后端。真实窗口用例也需要桌面显示会话。

设置 `VIBE_TEST_CHILD_LOG_DIR` 可为每次游戏启动保留单独的日志文件，
其中包含子进程的标准输出和错误输出。启动失败时，错误会附上日志路径。
例如，在工作区运行下面的命令。

```bash
VIBE_TEST_CHILD_LOG_DIR="$PWD/target/vdp-child-logs" \
  cargo test -p ui-demo --test vdp_ui -- --ignored --test-threads=1
```

Linux CI 通过 `WGPU_BACKEND=vulkan` 和 Mesa lavapipe 运行 UI 与离屏截图用例。
失败时可在对应 Actions run 下载 `headless-vdp-logs` artifact。

### `vibe vdp-relay`

```bash
vibe vdp-relay [--port 9229]
```

启动 VDP relay 中继服务器，用于 Web/WASM 游戏的 VDP 调试。

- 游戏（浏览器）连接到 `ws://<host>:<port>/game`
- 工具（CLI/Python 脚本）连接到 `ws://<host>:<port>/`
- Relay 负责在两者之间转发 JSON-RPC 消息

**典型使用流程**：

```bash
# 终端 1: 启动 relay
vibe vdp-relay

# 终端 2: 启动 web 游戏 (trunk serve)
cd examples/flappy-bird && trunk serve

# 终端 3: 打开浏览器后使用 CLI 调试
vibe rpc engine.info
vibe rpc engine.pause
vibe rpc game.inspect
```

---

## 实现自定义方法指南

用 `#[derive(Serialize)]` 快照写 `inspect`、用 `#[vibe2d::vdp::vdp_methods]` 声明宏写 `handle_vdp`（游戏规模变大时避免手抠 JSON）。游戏 `Cargo.toml` 的 `vdp` feature 需加 `dep:serde`：

```toml
[features]
vdp = ["vibe2d/vdp", "dep:serde_json", "dep:serde"]

[dependencies]
serde = { workspace = true, optional = true }
```

### 1. 实现 `inspect()` —— derive 快照

定义门控在 `vdp` feature 下的快照 struct，把要暴露的状态填进去再 `to_value`：

```rust
#[cfg(feature = "vdp")]
#[derive(serde::Serialize)]
struct MyInspect {
    state: &'static str,
    player: PlayerView,   // 嵌套结构用独立的 *View 快照
    enemies: usize,
}

#[cfg(feature = "vdp")]
#[derive(serde::Serialize)]
struct PlayerView { x: f32, y: f32, hp: u32 }

#[cfg(feature = "vdp")]
fn inspect(&self) -> serde_json::Value {
    let view = MyInspect {
        state: "playing",
        player: PlayerView { x: self.player_x, y: self.player_y, hp: self.player_hp },
        enemies: self.enemies.len(),
    };
    serde_json::to_value(&view).unwrap_or(serde_json::Value::Null)
}
```

- 纹理句柄等不可序列化字段用 `#[serde(skip)]`；键名不一致用 `#[serde(rename = "...")]`；enum 上加
  `#[cfg_attr(feature = "vdp", derive(serde::Serialize))]` + `#[serde(rename_all = "snake_case")]`。
- 状态里含外部/不可序列化类型（`AoiWorld`、glam `Vec2`、`Arc<HashMap>` 等）时，一律用独立快照 struct
  精选子集，**不要**在游戏主 struct 上整体 derive（参考 `examples/aoi-demo`）。

### 2. 实现 `handle_vdp()` —— typed 入参 + 声明宏

给方法加 typed 入参 struct（`#[derive(Deserialize)]`），宏自动生成 `dispatch_vdp()` 分发，`handle_vdp` 退化成一行转发器：

```rust
#[cfg(feature = "vdp")]
#[derive(serde::Deserialize)]
struct SetPlayerPos { x: f32, y: f32 }

#[cfg(feature = "vdp")]
#[vibe2d::vdp::vdp_methods]
impl MyGame {
    #[vdp("game.setPlayerPos")]
    fn vdp_set_player_pos(&mut self, p: SetPlayerPos)
        -> Result<serde_json::Value, String>
    {
        self.player_x = p.x;
        self.player_y = p.y;
        Ok(serde_json::json!({"x": p.x, "y": p.y}))
    }
}

#[cfg(feature = "vdp")]
fn handle_vdp(&mut self, method: &str, params: &serde_json::Value)
    -> Result<serde_json::Value, String>
{
    // 可选：先把某命名空间整体转发出去（如 aoi-demo 的 aoi.*）
    // if method.starts_with("aoi.") { return self.aoi.handle_vdp(method, params); }
    self.dispatch_vdp(method, params)
        .unwrap_or_else(|| Err(format!("Unknown method: {}", method)))
}
```

- 宏识别方法上的 `#[vdp("namespace.method")]`：命中时用 `vibe2d::vdp::from_params` 反序列化入参、
  `vibe2d::vdp::to_result` 序列化返回值；未命中返回 `None`（转发器据此 fallback / 命名空间转发）。
- 支持无参 `fn(&mut self)` 与带参 `fn(&mut self, p: P)`（`P: Deserialize`）两种签名；返回值可以是任意
  `Serialize` 类型（沿用旧响应形状最省事的是直接返回 `serde_json::json!({...})`）。
- 底层 helper `vibe2d::vdp::{from_params, to_result}` 也可在宏之外手动调用。
- 参考实现：`examples/mari0`（最全）、`examples/tetris`、`examples/flappy-bird`、`examples/aoi-demo`。

### 命名约定

- 引擎内置方法: `engine.*`（pause/resume/step/getTime/simulateInput/info）
- 游戏状态查询: `game.inspect`（内置）
- 游戏截图: `game.screenshot`（内置）
- 游戏自定义方法: `game.<camelCase>` （如 `game.setBirdY`、`game.setState`）
