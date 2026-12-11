import { createApp } from 'vue'
import { createRouter, createWebHistory } from 'vue-router'
import ElementPlus from 'element-plus'
import 'element-plus/dist/index.css'
import './style.css'
import './style-extra.css'
import App from './App.vue'
import Dashboard from './views/Dashboard.vue'
import AlertSettings from './views/AlertSettings.vue'
const router = createRouter({ history: createWebHistory(), routes: [{ path: '/', component: Dashboard }, { path: '/alerts', component: AlertSettings }] })
createApp(App).use(router).use(ElementPlus).mount('#app')
