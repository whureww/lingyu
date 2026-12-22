<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useIslandStore } from "../store/island";
import SvgIcon from "../components/SvgIcon.vue";

const island = useIslandStore();

// ---- 团子功能（从主设置迁移）：自主活动 / 持续任务 / 代主值守 / 消息通知 / 记忆管理 ----
interface MemoryEntry {
  time: string;
  kind: string;
  content: string;
}
const KIND_LABEL: Record<string, string> = {
  fact: "事实",
  preference: "偏好",
  habit: "习惯",
  event: "事件",
};
const memories = ref<MemoryEntry[]>([]);
const showMem = ref(false);
const notifyStatus = ref("");
let unlistenMemory: UnlistenFn | undefined;

async function loadNotifyStatus() {
  try {
    notifyStatus.value = await invoke<string>("pet_notify_status");
  } catch {
    notifyStatus.value = "error";
  }
}

async function loadMemories() {
  try {
    memories.value = await invoke<MemoryEntry[]>("pet_memory_list");
  } catch {
    memories.value = [];
  }
}

async function clearMemories() {
  if (!confirm("确定清空团子的全部记忆吗？它需要重新认识你。")) return;
  await invoke("pet_memory_clear").catch(() => {});
  await loadMemories();
}

// ---- 技能 / 提醒 / 网页盯梢 / 自动化规则 / 值守记录 ----
const standbyLog = computed(() => island.standbyLog);
const showStandbyLog = ref(false);
const showSkills = ref(false);
const showReminders = ref(false);
const showWatchers = ref(false);
const showRules = ref(false);
const skills = ref<Array<{ id: string; name: string; created: string }>>([]);
const reminders = ref<Array<{ id: string; text: string; daily: boolean; hour: number; minute: number }>>([]);
const watchers = ref<Array<{ id: string; url: string; note: string }>>([]);
const autoRules = computed(() => island.autoRules);

async function loadSkills() {
  skills.value = await invoke<Array<{ id: string; name: string; created: string }>>("skill_list").catch(() => []);
  if (skills.value.length) island.unlockAchievement("first_skill");
}
async function loadReminders() {
  reminders.value = await invoke<
    Array<{ id: string; text: string; daily: boolean; hour: number; minute: number }>
  >("reminder_list").catch(() => []);
}
async function loadWatchers() {
  watchers.value = await invoke<Array<{ id: string; url: string; note: string }>>("watcher_list").catch(() => []);
}
/** 一键执行技能：切回对话，把「用技能 XX」交给团子（它会先 run_skill 取回指令再执行） */
async function runSkill(name: string) {
  if (busy.value) return;
  showConfig.value = false;
  input.value = `用技能「${name}」`;
  await send();
}
async function removeSkill(id: string) {
  await invoke("skill_remove", { id }).catch(() => {});
  await loadSkills();
}
async function removeReminder(id: string) {
  await invoke("reminder_remove", { id }).catch(() => {});
  await loadReminders();
}
async function removeWatcher(id: string) {
  await invoke("watcher_remove", { id }).catch(() => {});
  await loadWatchers();
}
async function removeRule(id: string) {
  await island.removeRule(id);
}

interface Msg {
  role: "user" | "assistant";
  content: string;
  reasoning?: string;
}

const STORAGE_KEY = "island-ai-history";
const SUMMARY_KEY = "island-ai-summary";
/** 上下文窗口：每次发送只带最近 60 条 */
const CONTEXT_WINDOW = 60;
/** 积到窗口 + 20 条缓冲后触发一次压缩摘要 */
const COMPACT_THRESHOLD = CONTEXT_WINDOW + 20;

const GREETING: Msg = {
  role: "assistant",
  content:
    "你好呀，我是团子～(ฅ'ω'ฅ) 我可以帮你查电脑状态、读写文件、执行命令，还能自己看屏幕、动鼠标、敲键盘帮你操作电脑。重要的事我会先记住，越聊越懂你哦。高危操作会先征求你的同意！",
};

/** 上次对话保存在本地，重启应用后依旧保留，点「清空」才清除 */
function loadHistory(): Msg[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Msg[];
      if (Array.isArray(parsed) && parsed.length > 0) return parsed;
    }
  } catch {
    // 数据损坏时回退到欢迎语
  }
  return [GREETING];
}

const messages = ref<Msg[]>(loadHistory());

/** 显式保存：流式输出期间每个增量都触发 watch 会疯狂写 localStorage，改为关键节点手动保存 */
function saveHistory() {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(messages.value));
}

const input = ref("");
const busy = ref(false);
const stepText = ref("");
const showConfig = ref(false);
// 注意：字段名必须与 Rust 结构体一致（蛇形），否则保存时会被忽略
const cfg = ref({ api_base: "", api_key: "", model: "", fast_model: "", permission: "safe" });
const listEl = ref<HTMLElement | null>(null);
/** 正在流式生成的消息下标：生成期间思考过程块自动展开 */
const liveIndex = ref(-1);

function clearHistory() {
  messages.value = [GREETING];
  localStorage.removeItem(STORAGE_KEY);
  localStorage.removeItem(SUMMARY_KEY);
}

/**
 * 滑动摘要：被挤出 60 条窗口的旧对话压缩成「近况摘要」存 localStorage，
 * 每次发送随请求带给模型——解决旧对话滚出窗口后彻底失忆的问题。
 * 压缩成功后把已归档的旧消息从本地历史移除，避免重复摘要
 */
async function compactHistory() {
  if (messages.value.length < COMPACT_THRESHOLD) return;
  const overflow = messages.value.slice(0, messages.value.length - CONTEXT_WINDOW);
  if (overflow.length < 10) return;
  const old = localStorage.getItem(SUMMARY_KEY) ?? "";
  const text = overflow
    .map((m) => `${m.role === "user" ? "主人" : "团子"}：${m.content}`)
    .join("\n")
    .slice(-6000);
  try {
    const prompt =
      `请把下面这段主人和桌宠团子的对话压缩成一段不超过 300 字的「近况摘要」，` +
      `保留主人提到的事实、偏好、待办、聊过的话题和重要结论。` +
      (old ? `这是更早的旧摘要，请合并成一份：${old}\n` : "") +
      `\n对话：\n${text}`;
    const summary = await invoke<string>("ai_chat", {
      messages: [{ role: "user", content: prompt }],
    });
    const merged = summary.trim();
    if (merged) {
      localStorage.setItem(SUMMARY_KEY, merged.slice(0, 1000));
      messages.value = [GREETING, ...messages.value.slice(messages.value.length - CONTEXT_WINDOW)];
      saveHistory();
    }
  } catch {
    // 摘要失败静默：下轮对话再试，不影响正常聊天
  }
}

// 流式接收：Rust 每解析到一段增量就推一次事件，前端实时拼到正在生成的气泡上
let liveMsg: Msg | null = null;
let unlistenStep: UnlistenFn | undefined;
let unlistenStream: UnlistenFn | undefined;
let scrollPending = false;

function throttledScroll() {
  if (scrollPending) return;
  scrollPending = true;
  window.setTimeout(() => {
    scrollPending = false;
    scrollBottom();
  }, 200);
}

onMounted(async () => {
  cfg.value = await invoke("ai_get_config");
  // 团子功能：通知授权状态 + 记忆列表（记忆更新事件实时刷新）
  await loadMemories();
  await loadNotifyStatus();
  unlistenMemory = await listen<number>("pet-memory-updated", async () => {
    await loadMemories();
  });
  await loadSkills();
  await loadReminders();
  await loadWatchers();
  // 执行进度提示：工具开始执行时显示
  unlistenStep = await listen<{ tool: string }>("agent-step", (e) => {
    stepText.value = `正在执行：${e.payload.tool}`;
  });
  // 流式增量：reasoning = 思考过程，content = 回复正文
  unlistenStream = await listen<{ kind: string; text: string }>("agent-stream", (e) => {
    if (!liveMsg) return;
    if (e.payload.kind === "reasoning") {
      liveMsg.reasoning = (liveMsg.reasoning ?? "") + e.payload.text;
    } else if (e.payload.kind === "content") {
      liveMsg.content += e.payload.text;
    }
    throttledScroll();
  });
});

onUnmounted(() => {
  unlistenStep?.();
  unlistenStream?.();
  unlistenMemory?.();
});


function scrollBottom() {
  nextTick(() => {
    if (listEl.value) listEl.value.scrollTop = listEl.value.scrollHeight;
  });
}

async function send() {
  const text = input.value.trim();
  if (!text || busy.value) return;
  input.value = "";
  messages.value.push({ role: "user", content: text });
  saveHistory();
  scrollBottom();
  busy.value = true;
  stepText.value = "";
  island.setAiState("thinking");
  // 实时气泡：思考过程和回复由 agent-stream 事件增量填充
  const history = messages.value
    .slice(-60)
    .map((m) => ({ role: m.role, content: m.content }));
  const live: Msg = { role: "assistant", content: "", reasoning: "" };
  liveMsg = live;
  liveIndex.value = messages.value.length;
  messages.value.push(live);
  try {
    const reply = await invoke<{ content: string; reasoning: string }>(
      "ai_agent_send",
      {
        messages: history,
        summary: localStorage.getItem(SUMMARY_KEY) || undefined,
      },
    );
    live.content = reply.content;
    live.reasoning = reply.reasoning || "";
    island.bumpChat();
  } catch (e) {
    if (!live.content) {
      live.content = String(e);
    }
  } finally {
    liveMsg = null;
    liveIndex.value = -1;
    busy.value = false;
    stepText.value = "";
    island.setAiState("idle");
    island.setAgentApproval(null);
    if (!live.content && !live.reasoning) {
      messages.value = messages.value.filter((m) => m !== live);
    }
    saveHistory();
    scrollBottom();
    // 消息积压超过窗口阈值：后台把旧对话压缩成近况摘要（不阻塞下一条消息）
    void compactHistory();
    // 投喂/报错分析等挂起的提示词：上一次对话结束后自动补发
    const pending = island.aiPendingPrompt;
    if (pending && !busy.value) {
      island.aiPendingPrompt = null;
      input.value = pending;
      void send();
    }
  }
}

async function saveConfig() {
  await invoke("ai_save_config", { config: cfg.value });
  showConfig.value = false;
}

/** 切换权限模式：safe=高危需审批，max=最大权限直接执行 */
function setPermission(mode: string) {
  cfg.value.permission = mode;
}

/** 审批 AI 的高危操作 */
async function decideApproval(approved: boolean) {
  const req = island.agentApproval;
  if (!req) return;
  island.setAgentApproval(null);
  try {
    await invoke("ai_agent_approve", { id: req.id, approved });
  } catch (e) {
    messages.value.push({ role: "assistant", content: String(e) });
  }
}

/** 把 AI 最新一条回复下发手机（搭手机心跳送达）：带通知上下文时直接回复进会话，否则降级复制剪贴板 */
async function sendToPhone() {
  const last = [...messages.value].reverse().find((m) => m.role === "assistant");
  if (!last || !last.content.trim()) return;
  const ctx = island.phoneReplyCtx;
  try {
    await invoke("phone_send_text", {
      text: last.content.trim(),
      app: ctx?.app ?? "",
      title: ctx?.title ?? "",
    });
    island.phoneReplyCtx = null;
    island.showAiBubble(
      {
        kind: "done",
        text: "已请求发送！支持直接回复的通知会自动送进会话，不支持时手机会改为复制到剪贴板",
      },
      10000,
    );
  } catch (e) {
    island.showAiBubble({ kind: "error", text: String(e) }, 10000);
  }
}

const TOOL_NAME: Record<string, string> = {
  run_command: "执行命令",
  write_file: "写入文件",
  delete_path: "删除文件",
  look_screen: "看屏幕",
  list_windows: "查看窗口",
  activate_window: "切换窗口",
  list_apps: "查看已装软件",
  launch_app: "启动软件",
  start_activity: "开始持续任务",
  stop_activity: "停止任务",
  standby_reply: "代主人值守",
  mouse_move: "移动鼠标",
  mouse_click: "点击鼠标",
  mouse_scroll: "滚动滚轮",
  type_text: "打字",
  press_key: "按键",
  open_url: "打开网页",
  set_volume: "调音量",
};

// 报错分析 / 拖拽投喂等场景：自动发送待处理的提示词。
// immediate 必须开：提示词往往在卡片挂载前就已写入 store，挂载后值不再变化，
// 没有它时 watch 永远不触发（投喂后"迟迟没有总结"的根因）
watch(
  () => island.aiPendingPrompt,
  (prompt) => {
    if (!prompt || busy.value) return;
    island.aiPendingPrompt = null;
    showConfig.value = false;
    input.value = prompt;
    void send();
  },
  { immediate: true },
);
</script>

<template>
  <div class="ai">
    <div class="ai-top">
      <button class="toolbar-btn" @click="showConfig = !showConfig">
        {{ showConfig ? "返回对话" : "设置" }}
      </button>
      <span v-if="!showConfig" class="ai-hint">
        {{ cfg.permission === "max" ? "最大权限模式" : "普通模式 · 高危操作需确认" }}
        · 保留最近 60 条上下文
      </span>
      <button
        v-if="!showConfig"
        class="toolbar-btn clear"
        title="清空对话记录"
        @click="clearHistory"
      >
        清空
      </button>
      <button
        v-if="!showConfig && island.phone.device"
        class="toolbar-btn send-phone"
        title="把 AI 最新一条回复发送到手机剪贴板"
        @click="sendToPhone"
      >
        发到手机
      </button>
    </div>

    <div v-if="showConfig" class="ai-config">
      <label>
        接口地址
        <input v-model="cfg.api_base" placeholder="https://api.openai.com/v1" />
      </label>
      <label>
        API Key
        <input v-model="cfg.api_key" type="password" placeholder="sk-..." />
      </label>
      <label>
        模型
        <input v-model="cfg.model" placeholder="gpt-4o-mini" />
      </label>
      <label>
        快速模型（值守/自主任务用，可留空）
        <input v-model="cfg.fast_model" placeholder="留空则使用上面的主模型" />
      </label>
      <div class="perm-row">
        <span class="perm-label">操作权限</span>
        <div class="perm-options">
          <button
            class="toggle-pill"
            :class="{ on: cfg.permission !== 'max' }"
            title="执行命令/写文件/删除等高危操作前先征求你的同意"
            @click="setPermission('safe')"
          >
            普通模式
          </button>
          <button
            class="toggle-pill"
            :class="{ on: cfg.permission === 'max' }"
            title="AI 直接执行所有操作，不再弹窗确认"
            @click="setPermission('max')"
          >
            最大权限
          </button>
        </div>
      </div>
      <p class="perm-note">
        普通模式：AI 可自动查状态、读文件、打开网页；执行命令、写文件、删除文件前会弹卡片等你批准（120 秒未处理视为拒绝）。
        最大权限：所有操作直接执行，无需审批。
      </p>
      <button class="primary-btn" @click="saveConfig">保存配置</button>

      <!-- 团子功能：值守等 AI 专属功能集中在 AI 设置里管理 -->
      <div class="pet-block">
        <span class="pet-block-title">团子功能</span>
        <div class="pet-row">
          <span class="pet-label">自主活动</span>
          <button
            class="toggle-pill"
            :class="{ on: island.petAutonomous }"
            @click="island.togglePetAutonomous()"
          >
            {{ island.petAutonomous ? "开" : "关" }}
          </button>
        </div>
        <p class="pet-hint">开启后团子每隔几分钟自己活动一次：看屏幕、逛网页、软萌陪聊（仅限安全操作）</p>
        <div class="pet-row">
          <span class="pet-label">持续任务</span>
          <span v-if="island.petTask" class="pet-value">
            {{ island.petTask.desc }} · 第 {{ island.petTask.steps }} 步
            <button class="pet-mini-btn stop" @click="island.stopPetTask()">停止</button>
          </span>
          <span v-else class="pet-value muted">无（对团子说「一直帮我刷视频」即可启动）</span>
        </div>
        <div class="pet-row">
          <span class="pet-label">代主值守</span>
          <span class="pet-value">
            <button
              class="toggle-pill"
              :class="{ on: island.petStandby.armed }"
              @click="island.togglePetStandby()"
            >
              {{ island.petStandby.armed ? "已布防" : "布防" }}
            </button>
            {{ island.petStandby.replying ? "值守中：正在替你盯消息" : island.petStandby.armed ? "3 分钟无操作接管" : "" }}
          </span>
        </div>
        <p class="pet-hint">布防后你说去忙，团子 3 分钟没等到回复就会替你盯微信/QQ 并礼貌应酬；你一回来自动停</p>
        <div class="pet-row">
          <span class="pet-label">消息通知</span>
          <span class="pet-value" :class="{ muted: notifyStatus !== 'allowed' }">
            <template v-if="notifyStatus === 'allowed'">已授权：来消息 2 分钟无操作即接管</template>
            <template v-else-if="notifyStatus === 'denied'">
              未授权：去 Windows 设置 → 系统 → 通知，允许应用访问通知
            </template>
            <template v-else>{{ notifyStatus === "unspecified" ? "未授权（点「检测」重新获取）" : "通知监听不可用" }}</template>
            <button class="pet-mini-btn" @click="loadNotifyStatus">检测</button>
          </span>
        </div>
        <p class="pet-hint">布防期间收到 QQ/微信 通知：2 分钟无操作 → 团子接管代回复；期间有任何操作则取消本次</p>
        <div class="pet-row pet-memory-head" @click="showMem = !showMem">
          <span class="pet-label">团子的记忆（{{ memories.length }}）</span>
          <span class="pet-value muted">{{ showMem ? "收起" : "展开" }}</span>
        </div>
        <template v-if="showMem">
          <div v-if="memories.length" class="pet-memory-list">
            <div
              v-for="m in [...memories].reverse().slice(0, 12)"
              :key="m.time + m.content"
              class="pet-memory-item"
            >
              <span class="pet-memory-kind">{{ KIND_LABEL[m.kind] ?? m.kind }}</span>
              <span class="pet-memory-content">{{ m.content }}</span>
              <span class="pet-memory-time">{{ m.time.slice(5, 10) }}</span>
            </div>
          </div>
          <p v-else class="pet-hint">还没有记忆——多跟团子聊聊，它会记住你的偏好和习惯</p>
          <button v-if="memories.length" class="pet-mini-btn memory-clear" @click="clearMemories">
            清空记忆
          </button>
        </template>

        <!-- 值守记录：团子代主值守时每轮的汇报存档 -->
        <div class="pet-row pet-memory-head" @click="showStandbyLog = !showStandbyLog">
          <span class="pet-label">值守记录</span>
          <span class="pet-value muted">{{ showStandbyLog ? "收起" : `展开（${standbyLog.length}）` }}</span>
        </div>
        <template v-if="showStandbyLog">
          <div v-if="standbyLog.length" class="pet-memory-list">
            <div v-for="(l, i) in [...standbyLog].reverse()" :key="i" class="pet-memory-item">
              <span class="pet-memory-time">{{ l.time }}</span>
              <span class="pet-memory-content">{{ l.text }}</span>
            </div>
          </div>
          <p v-else class="pet-hint">还没有值守记录——布防后团子替你盯消息时，每轮汇报都会存档在这里</p>
        </template>

        <!-- 技能：主人教过的操作流程，一键重放 -->
        <div class="pet-row pet-memory-head" @click="showSkills = !showSkills">
          <span class="pet-label">团子技能</span>
          <span class="pet-value muted">{{ showSkills ? "收起" : `展开（${skills.length}）` }}</span>
        </div>
        <template v-if="showSkills">
          <div v-if="skills.length" class="pet-memory-list">
            <div v-for="s in skills" :key="s.id" class="pet-memory-item">
              <span class="pet-memory-kind">技能</span>
              <span class="pet-memory-content">{{ s.name }}</span>
              <button class="pet-mini-btn" @click="runSkill(s.name)">执行</button>
              <button class="pet-mini-btn stop" @click="removeSkill(s.id)">删</button>
            </div>
          </div>
          <p v-else class="pet-hint">
            还没有技能——对团子说「把刚才的操作记住当技能，叫 XX」就能创建，之后点「执行」一句话重放
          </p>
        </template>

        <!-- 提醒：自然语言设置的定时提醒 -->
        <div class="pet-row pet-memory-head" @click="showReminders = !showReminders">
          <span class="pet-label">提醒</span>
          <span class="pet-value muted">{{ showReminders ? "收起" : `展开（${reminders.length}）` }}</span>
        </div>
        <template v-if="showReminders">
          <div v-if="reminders.length" class="pet-memory-list">
            <div v-for="r in reminders" :key="r.id" class="pet-memory-item">
              <span class="pet-memory-kind">{{ r.daily ? "每天" : "一次" }}</span>
              <span class="pet-memory-content">
                {{ String(r.hour).padStart(2, "0") }}:{{ String(r.minute).padStart(2, "0") }} {{ r.text }}
              </span>
              <button class="pet-mini-btn stop" @click="removeReminder(r.id)">删</button>
            </div>
          </div>
          <p v-else class="pet-hint">还没有提醒——对团子说「三点提醒我开会」就能设置</p>
        </template>

        <!-- 网页盯梢 -->
        <div class="pet-row pet-memory-head" @click="showWatchers = !showWatchers">
          <span class="pet-label">网页盯梢</span>
          <span class="pet-value muted">{{ showWatchers ? "收起" : `展开（${watchers.length}）` }}</span>
        </div>
        <template v-if="showWatchers">
          <div v-if="watchers.length" class="pet-memory-list">
            <div v-for="w in watchers" :key="w.id" class="pet-memory-item">
              <span class="pet-memory-kind">盯</span>
              <span class="pet-memory-content">{{ w.note || w.url }}</span>
              <button class="pet-mini-btn stop" @click="removeWatcher(w.id)">删</button>
            </div>
          </div>
          <p v-else class="pet-hint">还没有盯梢——对团子说「帮我盯着 XX 的主页有更新就提醒」即可</p>
        </template>

        <!-- 自动化规则：某应用在前台时自动静音/值守静默 -->
        <div class="pet-row pet-memory-head" @click="showRules = !showRules">
          <span class="pet-label">自动化规则</span>
          <span class="pet-value muted">{{ showRules ? "收起" : `展开（${autoRules.length}）` }}</span>
        </div>
        <template v-if="showRules">
          <div v-if="autoRules.length" class="pet-memory-list">
            <div v-for="r in autoRules" :key="r.id" class="pet-memory-item">
              <span class="pet-memory-kind">规则</span>
              <span class="pet-memory-content">
                {{ r.match_app }}：{{ [r.mute_media ? "静音" : "", r.standby_silent ? "值守静默" : ""].filter(Boolean).join(" + ") }}
              </span>
              <button class="pet-mini-btn stop" @click="removeRule(r.id)">删</button>
            </div>
          </div>
          <p v-else class="pet-hint">
            还没有规则——对团子说「打开 XX 时帮我静音」「玩游戏时别代回消息」即可创建，规则应用在前台时自动生效
          </p>
        </template>

        <!-- 会议模式：确认入会后自动静音+转写纪要 -->
        <div class="pet-row pet-memory-head" @click="island.toggleMeeting()">
          <span class="pet-label">会议模式</span>
          <span class="pet-value muted">
            {{
              island.meeting.active
                ? `进行中（${island.meeting.app}）`
                : island.meeting.enabled
                  ? "已开启"
                  : "已关闭"
            }}
          </span>
          <button class="pet-mini-btn" @click.stop="island.toggleMeeting()">
            {{ island.meeting.enabled ? "关闭" : "开启" }}
          </button>
        </div>
        <p class="pet-hint">配置 API Key 后，连续 12 秒检测到会中窗口和默认播放设备上的会议音频时，自动静音并将系统声音送至云端转写。支持腾讯会议、Zoom 和 Teams。</p>
      </div>
    </div>

    <template v-else>
      <!-- 高危操作审批卡片 -->
      <div v-if="island.agentApproval" class="agent-approval">
        <span class="approval-title">
          <SvgIcon icon="warn" :size="15" />
          AI 请求{{ TOOL_NAME[island.agentApproval.tool] ?? island.agentApproval.tool }}
        </span>
        <span class="approval-detail">{{ island.agentApproval.detail }}</span>
        <div class="approval-actions">
          <button class="approval-btn deny" @click="decideApproval(false)">拒绝</button>
          <button class="approval-btn allow" @click="decideApproval(true)">允许执行</button>
        </div>
      </div>

      <div ref="listEl" class="ai-messages">
        <div v-for="(m, i) in messages" :key="i" class="ai-msg" :class="m.role">
          <details
            v-if="m.reasoning"
            class="msg-reasoning"
            :open="busy && i === liveIndex ? true : undefined"
          >
            <summary>思考过程</summary>
            <div class="reasoning-body">{{ m.reasoning }}</div>
          </details>
          {{ m.content }}
        </div>
        <div v-if="busy && stepText" class="ai-msg step">{{ stepText }}</div>
      </div>
      <div class="ai-input">
        <input
          v-model="input"
          placeholder="输入问题，或让 AI 帮你操作电脑"
          :disabled="busy"
          @keydown.enter="send"
        />
        <button class="toolbar-btn send" :disabled="busy" @click="send">发送</button>
      </div>
    </template>
  </div>
</template>
