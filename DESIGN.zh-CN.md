# Anima · 操作系统智能伙伴

[English](DESIGN.md) | 简体中文

更新时间为 2026-12-11。

Anima 是一个面向 Linux Wayland 桌面的原生智能体，目标是让操作系统拥有持续感知、主动关怀、人格表达、长期记忆以及实际协助用户的能力。它通过系统事件了解设备和工作状态，在恰当的时间给予简洁、有温度的反馈，并支持用户主动发起对话和系统操作。

## 1. 建设进度

当前整体功能覆盖率约 **98%**（52 项中 50 项已实现、2 项部分实现），按下方功能点统计，已实现计 1，部分实现计 0.5。实际运行验收另行记录。语音及情绪光球已按产品要求移除。

| 阶段 | 建设目标 | 功能覆盖率 | 当前状态 |
| --- | --- | ---: | --- |
| 第一阶段 | 系统感知、人格化通知、休息提醒 | 100% | 原定功能已有实现，最新版本待完整运行验收 |
| 第二阶段 | LLM 接入、上下文理解、主动决策 | 100% | 人格、多轮对话、Responses API、主动关怀与桌面计划 |
| 第三阶段 | 长期记忆、习惯学习、任务感知 | 91% | 本地检索、习惯统计、事件接口与记忆窗口 |
| 第四阶段 | 桌面交互、文字对话、情绪表达 | 100% | 原生文字对话、情绪状态及图表，待验收 |
| 第五阶段 | 系统操作、故障诊断、个性化自动化 | 100% | 桌面操作、只读诊断及可配置流程 |

以下使用三种状态标记具体功能。

- 已实现表示源码已有可调用的功能路径。
- 部分实现表示基础能力已经存在，仍有明确的功能缺口。
- 待实现表示属于项目规划。

## 2. 产品体验与设计约束

- 独立运行于操作系统，使用 Rust 和 GPUI 构建原生 Wayland 图形界面。
- 通过 systemd 用户服务融入桌面生命周期，支持 Niri、Hyprland 和 Umbriel 等合成器。
- 主动感知设备状态、用户活动、任务结果以及异常恢复。
- 保持自然、克制的情感表达，逐步支持朋友、恋人、家人、搭档和管家等可配置人格。
- 通知使用紧凑悬浮卡片、粗体标题、细情绪色条、边框呼吸灯、横向渐变和低干扰文字操作。
- 通过现有 Noctalia 为 Ghostty 生成的主题文件同步背景和前景色。情绪色继续使用独立的语义配色。
- 系统事实和提醒原因应来自实际观测数据。模型推理、系统操作与记忆使用都应有明确的用户控制入口。

## 3. 当前架构

```mermaid
flowchart TD
    HW["硬件与内核状态"] --> Monitor["anima daemon"]
    WL["Wayland ext-idle-notify-v1"] --> Monitor
    NM["NetworkManager / systemd"] --> Monitor
    Monitor --> Rules["事件判断、阈值、休息与提醒队列"]
    Rules --> Card["GPUI 通知窗口"]
    Rules --> Memory["本地 JSONL 记忆"]
    Shell["Zsh 任务事件 / anima run"] --> CLI["Anima CLI"]
    CLI --> Memory
    CLI --> Card
    Apps["应用通知"] --> Bus["anima-notifications<br/>Freedesktop D-Bus"]
    Bus --> Card
    Card --> Feedback["操作结果与反馈"]
    Feedback --> Rules
    Feedback --> Bus
    Theme["Ghostty 动态主题"] --> Card
    CLI --> Actions["系统操作适配"]
    Actions --> Desktop["窗口管理器、音量、亮度、电源"]
    CLI --> Model["可配置 LLM 聊天接口"]
    Model --> Card
```

当前两个常驻用户服务分别负责系统感知和标准桌面通知。GPUI 窗口根据事件按需启动。原生 Wayland 空闲监听运行在监控进程内部的线程中。

| 模块 | 当前实现 |
| --- | --- |
| [Cargo.toml](Cargo.toml) | Rust 依赖及 GPUI、zbus、sysinfo、Wayland 协议 |
| [src/main.rs](src/main.rs) | CLI 入口、任务执行、任务结果、对话与通知分发 |
| [src/monitor.rs](src/monitor.rs) | 系统监测、活动感知、事件判断、反馈、记忆与模型接口 |
| [src/notification.rs](src/notification.rs) | GPUI 原生卡片、动画、主题、提示音和交互 |
| [src/bus.rs](src/bus.rs) | Freedesktop Notifications 服务，通知队列、替换、关闭及操作信号 |
| [src/cognition.rs](src/cognition.rs) | 人格、多轮对话、记忆检索和桌面操作计划 |
| [src/actions.rs](src/actions.rs) | 系统操作、故障诊断、流程及自动化 |
| [src/memory.rs](src/memory.rs) | 记忆检索、管理、习惯学习与自动化建议 |
| [src/companion.rs](src/companion.rs) | GPUI 文字对话与情绪状态 |
| [package.nix](package.nix) | Nix 软件包 |
| [default.nix](default.nix) | Home Manager 用户服务、Zsh 任务 Hook |
| [flake.nix](flake.nix) | 独立软件包与 Home Manager 模块导出 |

## 4. 第一阶段 · 系统感知

功能覆盖率 100%（12 项已实现，0 项部分实现，共 12 项）。

| 能力 | 状态 | 实现方案 |
| --- | --- | --- |
| 温度感知 | 已实现 | sysinfo 读取硬件传感器，连续 3 次达到 85°C 触发，低于 75°C 恢复 |
| 内存感知 | 已实现 | 可用内存低于或等于 15% 提醒，恢复到 20% 后反馈 |
| CPU 感知 | 已实现 | 连续 6 次超过 85% 提醒，定位当前 CPU 占用最高的进程 |
| 磁盘感知 | 已实现 | 每 30 秒检查常用文件系统，剩余空间 10% 和 5% 分级提醒，15% 恢复 |
| 网络感知 | 已实现 | NetworkManager 连通性状态，连续两次采样确认断网或恢复 |
| 电池感知 | 已实现 | sysfs 电池状态，放电时 20%、10%、5% 分级提醒，充电或恢复至 25% 反馈 |
| 服务异常 | 已实现 | 每 30 秒检查 systemd 系统级及用户级失败服务，报告新增失败和退出失败状态 |
| 活跃与空闲 | 已实现 | Rust 原生 Wayland ext-idle-notify-v1，60 秒空闲阈值 |
| 休息关怀 | 已实现 | 活跃时累计专注时间，默认约 60 分钟提醒，支持休息 5 分钟或延后 20 分钟 |
| 原生通知 | 已实现 | GPUI Layer Shell，支持情绪色、通知时间、通知原因和文字操作 |
| 系统通知 | 已实现 | 注册 org.freedesktop.Notifications D-Bus 服务 |
| 数据趋势 | 已实现 | 最近最多 12 次温度、CPU 采样，以字符趋势图展示于提醒原因 |

### Wayland 活动感知

原生客户端通过 Wayland Registry 发现空闲通知管理器和 Seat。协议 v2 优先采用 input idle 通知，v1 使用普通 idle 通知。多个 Seat 全部空闲时判定为用户空闲。连接断开后状态转为未知，停止专注累计并每 30 秒重试。

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Active: 建立监听
    Active --> Idle: 所有 Seat 空闲 60 秒
    Idle --> Active: 任一 Seat 恢复活动
    Active --> Unknown: 协议不可用或连接中断
    Idle --> Unknown: 协议不可用或连接中断
```

Noctalia Shell 负责锁屏、关闭屏幕和休眠。Anima 负责用户活动感知与工作关怀。笔记本原有 batsignal 通知已调整为由 Anima 负责。

### 验收项

- 在三个目标合成器上验证空闲、恢复、锁屏、休眠唤醒以及 Caffeine 的行为。
- 使用模拟资源事件验证每类异常、恢复与分级状态。
- 检验温度传感器缺失、无电池、NetworkManager 不可用等情况。
- 验证通知服务唯一所有权、应用通知替换和关闭、长正文滚动及原因展开。
- 确认异常通知在不同桌面状态下的可见性与去重效果。

## 5. 第二阶段 · 智能体认知

功能覆盖率 100%（9 项已实现，0 项部分实现，共 9 项）。

| 能力 | 状态 | 实现方案 |
| --- | --- | --- |
| LLM 接口 | 已实现 | OpenAI 兼容 Chat Completions 与 Responses 接口 |
| 基础上下文判断 | 已实现 | 时间、活动状态、资源及进程 |
| 主动决策 | 已实现 | 活动状态、专注保护、历史反馈、提醒优先级、过期清理及可选 LLM 时机判断 |
| 人格配置 | 已实现 | JSON 配置称呼、性格与提醒偏好 |
| 多轮对话 | 已实现 | 本地会话保存最近 16 条消息 |
| 记忆参与推理 | 已实现 | 语义检索失败时回退关键词检索，可选共享相关记忆 |
| 模型工具调用 | 已实现 | 经确认执行结构化桌面动作并根据真实结果生成反馈 |
| 任务规划 | 已实现 | 最多五个已支持的桌面操作，逐步报告结果 |
| 多事件关联推理 | 已实现 | 最近两小时任务结果、专注时长、系统异常及反馈时间线参与聊天与主动决策 |

全部设置统一保存在 `~/.config/anima/config.json`，可从仓库中的 `config.example.json` 复制后修改。设置 XDG_CONFIG_HOME 时，文件位于相应目录下的 `anima/config.json`。在 `persona` 分区中配置人格。

```json
{
  "persona": {
  "name": "Anima",
  "address": "Juve",
  "personality": "friend",
  "style": "温柔、自然，少打扰",
  "reminders": true,
  "share_memory": false,
  "share_system_context": false,
  "model_notifications": false,
  "model_decisions": false,
  "adaptive_learning": true,
  "quiet_start": 23,
  "quiet_end": 7
  }
}
```

人格可选 friend、partner、family、colleague 和 butler。开启全部模型辅助功能时，将 share_memory、share_system_context、model_notifications 和 model_decisions 设为 true。省略 focus_minutes 以启用专注间隔学习。聊天历史位于 Anima 状态目录下的 conversation.json。默认保留多轮对话，本地任务记忆默认不发送给模型。启用 share_memory 后，聊天请求可包含匹配的本地记忆。

```bash
anima chat "今天工作有点累"
anima chat "你刚才建议我怎么休息？"
anima recall cargo
anima chat-reset
anima plan "打开 Zed 并切换到第三个工作区"
```

计划会先列出动作，等待终端确认。模型接口与实际桌面操作仍需端到端验收。

## 6. 第三阶段 · 长期记忆

功能覆盖率 91%（9 项已实现，2 项部分实现，共 11 项）。

| 能力 | 状态 | 实现方案 |
| --- | --- | --- |
| 本地记忆 | 已实现 | XDG_STATE_HOME/anima/memory.jsonl，默认位于 ~/.local/state/anima/ |
| 任务结果 | 已实现 | `anima done`、`anima failed`、`anima run` 与 Zsh Hooks |
| 自动任务感知 | 已实现 | 识别常用构建、测试命令，执行超过或等于 3 秒后记录退出状态与耗时 |
| 成就回顾 | 已实现 | 按日期读取完成事项，支持昨日与今日回顾 |
| 提醒反馈 | 已实现 | 记录事件类型与用户选择 |
| 习惯学习 | 已实现 | 近 30 天最多 20 次有效休息反馈、七天活跃统计及重复流程建议 |
| 纪念日 | 已实现 | 基于首次本地记录日期检测年度纪念日 |
| 记忆检索 | 已实现基础能力 | 中英文关键词、概念关联及可配置 Embedding 向量检索 |
| Embedding 服务可用性 | 部分实现 | 客户端已实现，供应商此前返回 model_not_found |
| IDE / Agent 任务事件 | 部分实现 | 通用事件入口，Zed 全局任务与 Codex notify 适配 |
| 记忆管理界面 | 已实现 | GPUI 浏览、分类、搜索、编辑、删除确认及 CLI 管理 |

保留原 JSONL 格式，使用文件锁及原子替换保护并发写入和修改。

```bash
anima memories
anima habits
anima memory cargo
anima memory add "值得记住的事情"
anima memory edit <记录ID> "修改内容"
anima memory delete <记录ID>
anima event zed started "构建任务"
anima event zed completed "构建任务"
```

语义检索使用独立 Embedding 接口，向量按记录缓存并按余弦相似度排序。在 `~/.config/anima/config.json` 的 `embedding` 分区配置 OpenAI 兼容接口 url、model 和可选 api_key。执行 `anima semantic "查询内容"` 时会把最多 200 条最近的任务、笔记及 Agent 事件文本提供给所选接口。

Embedding 配置示例：

```json
{
  "embedding": {
  "url": "https://api.example.com/v1",
  "model": "text-embedding-3-small",
  "api_key": "your-api-key"
  }
}
```

Zed 的全局任务包含 Anima Cargo build、Cargo test 和 npm test。任务由 anima run 包装并记录真实退出状态。Codex 用户配置支持 `notify = ["anima", "codex-notify"]`，记录回合结束事件。

## 7. 第四阶段 · 情感表达

功能覆盖率 100%（8 项已实现，0 项部分实现，共 8 项）。

### 当前视觉规范

| 属性 | 设计 |
| --- | --- |
| 宽度 | 卡片 320 逻辑像素，两侧各留 8 像素阴影空间 |
| 排版 | Noto Sans CJK SC，14px 粗体标题，13px 正文，12px 辅助信息 |
| 标题 | 左侧 2px 情绪色竖条，右侧实际时间 |
| 布局 | 水平内边距 10px、垂直 7px，正文最多预览两行，超出可滚动，原因最多预览三行 |
| 边缘 | 14px 圆角、1px 发光边缘与更明显的呼吸光晕 |
| 动画 | 240ms 淡入、180ms 淡出、220ms 原因淡入 |
| 主题 | 读取 ~/.config/ghostty/themes/noctalia 或 XDG_CONFIG_HOME 对应路径 |
| 提示音 | 成功、关怀和告警使用不同桌面音效 |

| 情绪 | 当前色值 | 动效 |
| --- | --- | --- |
| 平静 | #7FA38D | 4.2 秒呼吸 |
| 关怀 | #E8A46E | 3.6 秒呼吸 |
| 告警 | #D96B52 | 3.8 秒呼吸 |
| 成就 | #EAB875 | 1.4 秒收束动画 |
| 夜晚 | #A69ACB | 5 秒呼吸 |
| 紧急 | #EF806C | 2.4 秒呼吸 |

通知使用边框光效，对话窗口显示文字情绪状态。情绪事件保存在本地记忆，30 分钟后回归平静。

| 能力 | 状态 |
| --- | --- |
| 原生悬浮通知、主题与情绪动画 | 已实现 |
| 提醒原因展开、短正文和长正文布局 | 已实现，待视觉回归验收 |
| 场景提示音 | 已实现播放调用，待实际音频验收 |
| 晨间问候、深夜关怀 | 已实现 |
| 完整入场、展开及消失过渡 | 已实现，待桌面视觉验收 |
| 微型图表 | 已实现，基于实际采样的柱状趋势图 |
| 全局 GPUI 对话界面 | 已实现基础界面 |
| 持续情绪状态 | 已实现，事件驱动的文字情绪状态 |

通过 `anima companion-ui` 或 Super+Alt+Space 打开文字对话窗口。按用户要求已移除语音识别和合成，保留场景提示音。

## 8. 第五阶段 · 系统操作

功能覆盖率 100%（12 项已实现，0 项部分实现，共 12 项）。

| 能力 | 状态 | 实现方案 |
| --- | --- | --- |
| 启动应用 | 已实现 | gtk-launch 与应用 ID |
| 切换应用窗口 | 已实现 | 合成器窗口列表与焦点 IPC |
| 最大化、全屏 | 已实现 | 合成器原生窗口指令 |
| 工作区切换 | 已实现 | Niri、Hyprland、Umbriel IPC 适配 |
| 音量及静音 | 已实现 | wpctl |
| 亮度 | 已实现 | brightnessctl |
| 锁屏、休眠、关机 | 已实现 | loginctl、systemctl，休眠和关机使用显式确认短语 |
| 故障诊断 | 已实现基础能力 | diagnose 汇总资源、进程、磁盘、温度、网络和失败服务 |
| LLM 驱动操作 | 已实现 | 结构化操作调用及确认、真实结果反馈 |
| 多步骤任务执行 | 已实现 | 按明确目标组织步骤、执行和结果检查 |
| 个性化自动化 | 已实现 | 手动流程、定时与通知事件触发、重复防护、学习建议 |
| 多因素故障根因分析 | 已实现 | 结合 CPU、内存、IO PSI、近期 OOM、温度及磁盘容量形成可能原因与处理建议 |

可使用 `anima diagnose` 查看本机诊断报告。

在 `~/.config/anima/config.json` 的 `routines` 分区中配置桌面流程。

```json
{
  "routines": {
  "工作模式": [
    {"action": "workspace", "index": 3},
    {"action": "open", "app": "dev.zed.Zed"}
  ]
  }
}
```

执行 `anima routine` 列出流程，`anima routine 工作模式` 显示步骤并请求确认。执行失败时停止后续步骤。执行结果写入本地记忆。

各合成器的 IPC 适配仍需要逐项运行验收。后续操作能力使用明确的动作接口，涉及电源和其他重要状态变化时由用户授权。

## 9. 场景与交互

| 场景 | 表达示例 | 当前实现 |
| --- | --- | --- |
| 温度过高 | 我有点发烫了。让我歇一会儿吧。 | 温度、CPU 指标、趋势、稍后提醒 |
| 内存不足 | 可用内存不多啦，先保存一下工作吧。 | 剩余内存比例及恢复提醒 |
| 后台高负载 | 你离开时，这个进程仍在忙个不停。 | CPU 高占用进程、编译与空闲场景判断 |
| 长时间专注 | 放慢一点，喝口水吧。 | 活跃计时、休息五分钟、延后提醒 |
| 构建成功 | 做到了！任务顺利结束啦。 | 任务退出状态及耗时记录 |
| 构建失败 | 慢慢来，我们可以再试一次。 | 任务失败记录与鼓励 |
| 每日首次活动 | 早上好，今天也一起加油吧。 | 每日问候、昨日回顾入口 |
| 深夜工作 | 夜深了，手上的事可以慢慢收尾了。 | 23 点后活跃时触发、今日回顾 |
| 共同记忆 | 今天完成了这些事情。 | 日期回顾及首次记录纪念日 |
| 对话 | 今天工作有点累。 | 显式 CLI 模型聊天 |

## 10. 使用和验收入口

```bash
anima demo
anima show alert "我有点发烫了" "温度偏高，请休息一下。" "模拟温度 92°C"
anima done "完成 Anima 的系统感知功能"
anima failed "测试任务"
anima review
anima run cargo test
anima ask "声音小一点"
anima ask "切换到第三个工作区"
```

### 系统通知

```bash
notify-send "Anima 测试" "检查标题、正文和动画"
notify-send "带操作的通知" "请选择" -A yes="好的" -A later="稍后"
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications GetServerInformation
systemctl --user status anima anima-notifications
journalctl --user -u anima -u anima-notifications -f
```

### 模型配置

在 `~/.config/anima/config.json` 的 `llm` 分区中保存第三方 OpenAI 兼容接口配置。

```json
{
  "llm": {
    "url": "https://api.example.com/v1",
    "wire_api": "responses",
    "model": "your-model",
    "api_key": "your-api-key"
  }
}
```

使用 `chmod 600 ~/.config/anima/config.json` 限制配置文件读取权限。环境变量 ANIMA_LLM_URL、ANIMA_LLM_MODEL、ANIMA_LLM_KEY 优先于文件对应字段。wire_api 支持 responses 和 chat（默认），url 可填写 /v1 基础地址或对应的完整接口地址。ANIMA_LLM_WIRE_API 可覆盖协议配置。接口无需认证时可以省略 api_key。每次模型请求重新读取配置。

调用 `anima chat "今天工作有点累"` 进行测试。当前显式对话将用户输入及最近会话历史发送到配置的接口。只有开启 share_memory 才会额外发送匹配的本地任务记忆。

`ANIMA_MUTE` 可用于关闭情绪提示音。

### 自定义提醒

在 `~/.config/anima/config.json` 的 `reminders` 分区中保存定时或场景提醒。

```json
{
"reminders": [
  {"time": "12:00", "message": "记得吃午饭。"},
  {"event": "break", "message": "喝口水，活动一下肩膀。"}
]
}
```

## 11. 构建与验收状态

主动决策版本已通过 Nix 软件包构建。个性化学习版本首次构建在活跃时段格式化处报 E0425，已修正变量引用。包含紧凑通知的最新版本需要重新构建确认。此前软件包构建的 Cargo check 阶段执行成功，但项目当前没有 Rust 单元测试。

人格、模型、Embedding、流程、自动化和提醒设置统一保存在 `~/.config/anima/config.json`。此前 Embedding 接口实测返回 model_not_found，尚需重新验证。用户已报告配置 Codex notify，实际回调待确认。通知正文和中文输入法仍需在实际桌面验证。

## 12. 剩余工作

| 优先级 | 工作 | 原因 |
| --- | --- | --- |
| P0 | 最新版本构建及部署 | 确认个性化学习修复、紧凑通知编译与用户服务运行 |
| P0 | Embedding 接口实测 | 第三方模型此前不可用 |
| P1 | 桌面运行验收 | 各合成器、长正文滚动、输入法、提示音、通知动作与自动化 |
| P2 | IDE / Agent 集成验收 | 验证 Zed 与 Codex 真实任务事件 |

## 13. 上下文与自动化

`config.json` 的 `persona` 分区中，`share_system_context` 可设为 true，允许显式聊天携带本地时间与内存摘要。默认关闭。执行模型生成的桌面计划后，会根据真实执行结果生成简短反馈，模型请求失败时保留本地结果。

`anima diagnose` 增加 CPU、内存、I/O PSI 压力、OOM 日志计数及高内存进程。`anima diagnose <unit> --user` 查看用户服务状态及近期日志。

在 `~/.config/anima/config.json` 的 `automations` 分区中配置定时或提醒事件触发的桌面自动化。

```json
{
"automations": [
  {
    "id": "evening",
    "enabled": true,
    "time": "23:00",
    "actions": [{"action": "brightness_set", "percent": 30}]
  },
  {
    "id": "focus",
    "enabled": true,
    "event": "greeting",
    "actions": [{"action": "volume_set", "percent": 25}, {"action": "workspace", "index": 3}]
  }
]
}
```

定时规则在桌面活跃且匹配分钟时执行。事件规则在对应通知显示时执行。每个 ID 每日最多执行一次，执行记录持久化以避免服务重启后重复触发。支持 open、workspace、volume_set、brightness_set。失败时停止后续步骤，结果保存在 automation 记忆记录中。

### 主动提醒决策

本地决策默认启用。资源告警优先显示，休息、日程及用户请求的回顾优先于普通关怀。普通关怀在桌面空闲、免打扰时段、休息期间或专注时间达到设定目标的一半时等待合适时机。普通关怀之间至少间隔两分钟，最近 24 小时内最近八次反馈中有三次主动关闭时，间隔延长至十分钟。普通关怀等待超过 30 分钟时过期，已经恢复的资源告警也会从等待队列清除。

将 `config.json` 的 `persona` 分区中 `model_decisions` 设为 true 可使用现有 LLM 接口辅助判断普通关怀的合适时机。模型只接收事件类别、本地小时、已专注分钟数和近期关闭次数，每条提醒至多咨询一次，允许推迟两分钟。请求在后台执行，接口失败时按本地规则处理。资源告警和休息提醒保留本地优先级。决策结果记录于本地记忆，可用 `anima memory decision` 查询。

### 个性化学习

默认启用本地自适应学习。近期 30 天内至少三次有效休息反馈后，依据延后休息的比例调整专注间隔为 60、70 或 80 分钟。服务每五分钟更新学习结果，休息反馈后立即更新。显式设置的 focus_minutes 优先。普通提醒的间隔也根据近期主动关闭次数调整。

`anima habits` 查看近七天的活跃时间、任务统计、当前专注提醒间隔与重复流程建议数量。`anima suggestions` 输出学习到的自动化建议。过去 30 天内，在同一 15 分钟时段的至少三个不同日期成功手动运行同一个流程后，生成对应的定时规则草案。草案中的 enabled 默认为 false，可检查后复制到 `config.json` 的 `automations` 分区并按需启用。当前支持应用启动、工作区、绝对音量和亮度设定。

将 `config.json` 的 `persona` 分区中 `adaptive_learning` 设为 false 可关闭自适应调整及重复流程建议。学习数据通过已有本地记忆保存。


### 深度上下文与综合诊断

`anima context` 查看最近两小时的事件类别计数、专注分钟数及最多十二条事件时间线。开启 share_system_context 后，聊天和可选模型辅助决策可使用这些聚合数据。任务名称和具体日志内容保留在本地，相关记忆仍由 share_memory 单独控制。

`anima diagnose` 提供基于当前观测的综合诊断，包括 CPU 负载与调度等待、可用内存与内存等待、近三十分钟 OOM 匹配日志、I/O 与内存压力、磁盘容量和温度。报告列出可能原因及对应建议，并标明不可用的指标。这些依据用于判断资源瓶颈，需要结合实际应用表现确认。
