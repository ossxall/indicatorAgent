import './assets/main.css'
import 'open-charts/style.css'
import { createApp } from 'vue'
import { createPinia } from 'pinia'
import ui from '@nuxt/ui/vue-plugin'
import App from './App.vue'

const app = createApp(App)

app.use(createPinia())
app.use(ui, { router: false })

app.mount('#app')
