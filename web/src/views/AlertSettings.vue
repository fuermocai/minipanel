<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'

const config = ref<any>({ enabled: true, disk_warning_percent: 80, disk_critical_percent: 90, inode_critical_percent: 90, free_space_critical_gb: 5, interval_seconds: 60, cooldown_minutes: 60, smtp_host: '', smtp_port: 587, smtp_username: '', smtp_password: '', mail_from: '', mail_to: '', notify_recovery: true })
const events = ref<any[]>([]), saving = ref(false)
onMounted(async () => { try { config.value = await (await fetch('/api/alerts/config')).json(); events.value = await (await fetch('/api/alerts/events')).json() } catch { /* The page remains editable if loading fails. */ } })
async function save() {
  saving.value = true
  try {
    const r = await fetch('/api/alerts/config', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(config.value) })
    if (!r.ok) throw Error((await r.json()).error || '保存失败')
    config.value = await r.json(); ElMessage.success('配置已保存')
  } catch (e: any) { ElMessage.error(e.message) } finally { saving.value = false }
}
</script>

<template>
  <div class="grid settings-grid">
    <section class="card form-card">
      <h2>磁盘告警规则</h2><p class="form-note">监控所有挂载点，达到阈值后记录告警事件。重复告警按冷却时间抑制。</p>
      <el-form label-position="top">
        <el-form-item label="启用磁盘告警"><el-switch v-model="config.enabled" /></el-form-item>
        <el-form-item label="预警阈值 (%)"><el-input-number v-model="config.disk_warning_percent" :min="1" :max="99" /></el-form-item>
        <el-form-item label="严重阈值 (%)"><el-input-number v-model="config.disk_critical_percent" :min="2" :max="100" /></el-form-item>
        <el-form-item label="Inode 严重阈值 (%)"><el-input-number v-model="config.inode_critical_percent" :min="1" :max="100" /></el-form-item>
        <el-form-item label="可用空间严重阈值 (GiB)"><el-input-number v-model="config.free_space_critical_gb" :min="0" :max="100000" :step="1" :precision="1" /></el-form-item>
        <el-form-item label="检测周期 (秒)"><el-input-number v-model="config.interval_seconds" :min="5" :max="3600" /></el-form-item>
        <el-form-item label="重复告警抑制 (分钟)"><el-input-number v-model="config.cooldown_minutes" :min="1" :max="10080" /></el-form-item>
        <el-form-item label="恢复后通知"><el-switch v-model="config.notify_recovery" /></el-form-item>
      </el-form>
    </section>
    <section class="card form-card">
      <h2>SMTP 邮件配置</h2><p class="form-note">告警邮件通过 SMTP STARTTLS 发送。配置会保存在本机 SQLite；当前页面不提供发送测试按钮。</p>
      <el-form label-position="top">
        <el-form-item label="SMTP 服务器"><el-input v-model="config.smtp_host" placeholder="smtp.example.com" /></el-form-item>
        <el-form-item label="端口"><el-input-number v-model="config.smtp_port" :min="1" :max="65535" /></el-form-item>
        <el-form-item label="用户名"><el-input v-model="config.smtp_username" /></el-form-item>
        <el-form-item label="密码"><el-input v-model="config.smtp_password" type="password" show-password /></el-form-item>
        <el-form-item label="发件人"><el-input v-model="config.mail_from" /></el-form-item>
        <el-form-item label="收件人"><el-input v-model="config.mail_to" /></el-form-item>
      </el-form>
      <div class="save-row"><el-button type="primary" :loading="saving" @click="save">保存配置</el-button></div>
    </section>
  </div>
  <section class="card section" style="padding:19px"><h3 class="section-title">告警记录</h3><table v-if="events.length" class="table"><thead><tr><th>时间</th><th>挂载点</th><th>级别</th><th>详情</th></tr></thead><tbody><tr v-for="e in events" :key="e.id"><td class="mono">{{ new Date(e.ts).toLocaleString() }}</td><td class="mono">{{ e.mount }}</td><td><span :class="['tag', e.level === 'critical' ? 'critical' : '', e.level === 'recovery' ? 'recovery' : '']">{{ e.level === 'critical' ? '严重' : e.level === 'recovery' ? '恢复' : '预警' }}</span></td><td>{{ e.message }}</td></tr></tbody></table><div v-else class="event-empty">暂无告警记录</div></section>
</template>
