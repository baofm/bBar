<script setup lang="ts">
import { Check, ShieldAlert, ShieldCheck } from '@lucide/vue'

defineProps<{ permissions: string[]; grantedPermissions?: string[] }>()

const labels: Record<string, string> = {
  'storage:plugin': '保存和读取此插件的数据',
  'clipboard:read': '读取剪贴板中的文本',
  'clipboard:write': '将处理结果写入剪贴板',
  'files:read': '读取你选择的文本文件',
  'files:write': '保存文本到你选择的文件',
  'files:binary': '读取所选文件、保存二进制文件',
  'files:open': '打开和定位本地文件，可运行可执行文件、脚本和快捷方式',
  'native:run': '运行插件携带的原生程序',
  'files:directory': '访问你选择的目录及其中的文件',
  'system:context': '获取调用前的活动窗口和系统信息',
  'system:open': '打开链接、文件和系统设置',
  'system:notify': '显示桌面通知并播放系统提示音',
  'screen:capture': '截取屏幕或指定窗口画面',
  'input:simulate': '向你选择的窗口发送键盘和鼠标输入',
  'windows:create': '创建附加窗口并在此插件窗口间通信',
  'features:manage': '动态添加和管理此插件的功能指令',
  'credentials:store': '在系统凭据库中保存和读取此插件的密钥',
  'schedule:manage': '提出和管理定时任务，执行前需在自动任务中批准',
  'media:image': '处理所选图片的尺寸、裁剪与格式',
  'media:process': '使用本机媒体工具执行音视频转换任务',
  'ai:invoke': '调用你配置的 AI 模型服务',
  'tools:register': '注册供本机 AI 或 MCP 客户端调用的工具',
  'browser:control': '创建隔离浏览器并自动操作网页、提取内容和导出画面',
}

function permissionLabel(permission: string) {
  return permission.startsWith('http:') ? `请求 ${permission.slice(5)}` : labels[permission] || permission
}
</script>

<template>
  <div class="permission-panel">
    <div class="permission-heading"><ShieldCheck :size="16" /><h3>{{ permissions.length ? '此插件需要以下能力' : '此插件无需额外能力' }}</h3></div>
    <ul v-if="permissions.length">
      <li v-for="permission in permissions" :key="permission">
        <Check :size="13" />
        <div class="permission-copy"><span>{{ permissionLabel(permission) }}</span><code>{{ permission }}</code></div>
        <span v-if="grantedPermissions && !grantedPermissions.includes(permission)" class="permission-added">新增</span>
      </li>
    </ul>
    <div v-if="permissions.includes('native:run')" class="permission-native-notice"><ShieldAlert :size="16" /><p>原生程序将以当前用户的系统权限运行，可访问文件和网络，不受 WebView 沙箱限制。请仅允许运行你信任的插件。</p></div>
  </div>
</template>

<style scoped>
.permission-copy > span { overflow-wrap: anywhere; }
</style>
