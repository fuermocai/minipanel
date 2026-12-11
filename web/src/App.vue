<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { ElMessage } from 'element-plus'

const route = useRoute()
const authenticated = ref(false), setupRequired = ref(false), loading = ref(true), submitting = ref(false), password = ref(''), error = ref('')
async function loadSession() {
  try { const r = await fetch('/api/auth/session'); if (!r.ok) throw Error(); const state = await r.json(); authenticated.value = state.authenticated; setupRequired.value = state.setup_required; error.value = '' }
  catch { error.value = '无法连接服务，请检查后端是否已启动' }
  finally { loading.value = false }
}
async function submitAuth() {
  submitting.value = true
  try {
    const action = setupRequired.value ? 'setup' : 'login'
    const r = await fetch(`/api/auth/${action}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ password: password.value }) })
    if (!r.ok) { const body = await r.json().catch(() => ({})); throw Error(body.error || (setupRequired.value ? '设置密码失败' : '密码错误')) }
    password.value = ''; await loadSession(); ElMessage.success(setupRequired.value ? '管理员密码已设置' : '登录成功')
  } catch (e: any) { error.value = e.message }
  finally { submitting.value = false }
}
async function logout() {
  try { await fetch('/api/auth/logout', { method: 'POST' }) } finally { authenticated.value = false; password.value = '' }
}
onMounted(loadSession)
</script>

<template>
  <div v-if="loading" class="auth-loading">正在检查登录状态…</div>
  <div v-else-if="!authenticated" class="auth-page">
    <section class="card auth-card">
      <div class="brand-icon auth-icon">M</div><h1>{{ setupRequired ? '设置管理员密码' : '登录 MiniPanel' }}</h1>
      <p class="form-note">{{ setupRequired ? '首次使用，请设置管理员密码（至少 12 个字符）。' : '请输入管理员密码以继续。' }}</p>
      <el-form @submit.prevent="submitAuth"><el-form-item label="管理员密码"><el-input v-model="password" type="password" show-password autocomplete="current-password" @keyup.enter="submitAuth" /></el-form-item></el-form>
      <div v-if="error" class="auth-error">{{ error }}</div>
      <el-button class="auth-submit" type="primary" :loading="submitting" :disabled="password.length === 0" @click="submitAuth">{{ setupRequired ? '设置密码' : '登录' }}</el-button>
    </section>
  </div>
  <div v-else class="shell">
    <aside class="sidebar"><div class="brand"><div class="brand-icon">M</div><div><b>MiniPanel</b><small>SERVER OBSERVABILITY</small></div></div><div class="nav-label">工作区</div><router-link to="/" class="nav-item"><span>◉</span>监控概览</router-link><router-link to="/alerts" class="nav-item"><span>⚙</span>告警设置</router-link><div class="side-bottom"><span class="status-dot"></span>采集服务运行中</div></aside>
    <main class="main"><header><div><div class="breadcrumb">MiniPanel <span>/</span> {{ route.path === '/alerts' ? '告警设置' : '监控概览' }}</div><h1>{{ route.path === '/alerts' ? '告警设置' : '监控概览' }}</h1></div><div class="header-actions"><div class="live"><span class="status-dot"></span>实时监控</div><el-button size="small" @click="logout">退出登录</el-button></div></header><router-view /></main>
  </div>
</template>
