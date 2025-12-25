<template>
  <div id="app">
    <div class="container">
      <div style="display: flex; justify-content: space-between; align-items: flex-start; margin-bottom: 1rem;">
        <div>
          <h1>🚀 VPS Docker Swarm Setup</h1>
          <p style="margin-bottom: 2rem; color: #86868b;">
            Автоматическая настройка Ubuntu 24 Server под Docker Swarm
          </p>
        </div>
        <div style="display: flex; gap: 0.5rem; align-items: center;">
          <button 
            @click.stop="resetAll" 
            class="btn-reset"
            :disabled="isProcessing"
            title="Сбросить все настройки и начать заново"
            type="button"
            style="cursor: pointer;"
          >
            🔄 Сбросить все
          </button>
          <button 
            @click="showLogs = !showLogs" 
            class="btn-logs"
            :class="{ active: showLogs }"
          >
            {{ showLogs ? 'Скрыть логи' : 'Показать логи' }}
            <span v-if="logs.length > 0" class="log-badge">{{ logs.length }}</span>
          </button>
        </div>
      </div>

      <!-- Индикатор шагов -->
      <div class="card">
        <div class="step-indicator">
          <div :class="['step', currentStep >= 1 ? 'active' : '', currentStep > 1 ? 'completed' : '']">
            <div class="step-number">1</div>
            <div class="step-label">Подключение</div>
          </div>
          <div :class="['step', currentStep >= 2 ? 'active' : '', currentStep > 2 ? 'completed' : '']">
            <div class="step-number">2</div>
            <div class="step-label">Базовая настройка</div>
          </div>
          <div :class="['step', currentStep >= 3 ? 'active' : '', currentStep > 3 ? 'completed' : '']">
            <div class="step-number">3</div>
            <div class="step-label">Docker Swarm</div>
          </div>
        </div>
      </div>

      <!-- Шаг 1: Подключение -->
      <div v-if="currentStep === 1" class="card">
        <h2>Шаг 1: Подключение к серверу</h2>
        
        <div v-if="connectionError" class="alert alert-error">
          {{ connectionError }}
        </div>

        <!-- Выбор способа подключения -->
        <div class="form-group">
          <label>Способ подключения</label>
          <div style="display: flex; gap: 1rem; margin-top: 0.5rem;">
            <label style="display: flex; align-items: center; gap: 0.5rem; cursor: pointer;">
              <input
                type="radio"
                v-model="connectionMethod"
                value="password"
                :disabled="isProcessing"
              />
              <span>Пароль (для начальной настройки)</span>
            </label>
            <label style="display: flex; align-items: center; gap: 0.5rem; cursor: pointer;">
              <input
                type="radio"
                v-model="connectionMethod"
                value="key"
                :disabled="isProcessing"
              />
              <span>SSH ключ (пропустить начальную настройку)</span>
            </label>
          </div>
        </div>

        <!-- Подключение по SSH ключу (из SSH config) -->
        <div v-if="connectionMethod === 'key'" class="form-group">
          <label for="sshHostname">Имя SSH хоста (из ~/.ssh/config)</label>
          <input
            id="sshHostname"
            :key="`sshHostname-${resetKey}`"
            v-model="sshHostname"
            type="text"
            placeholder="my-server"
            :disabled="isProcessing"
            @blur="loadSshConfigFromHostname"
          />
          <small style="color: #86868b; display: block; margin-top: 0.5rem;">
            Введите имя хоста из SSH config. Конфигурация будет загружена автоматически.
          </small>
        </div>

        <!-- Пароль пользователя для sudo (опционально, если sudo требует пароль) -->
        <div v-if="connectionMethod === 'key'" class="form-group">
          <label for="userPasswordForSudo">Пароль пользователя для sudo</label>
          <input
            id="userPasswordForSudo"
            :key="`userPasswordForSudo-${resetKey}`"
            v-model="userPasswordForSudo"
            type="password"
            placeholder="Введите пароль пользователя для выполнения sudo команд"
            :disabled="isProcessing"
          />
          <small style="color: #86868b; display: block; margin-top: 0.5rem;">
            <strong>Важно:</strong> Если пользователь не настроен с NOPASSWD в sudoers, необходимо указать пароль.
            Если оставить пустым, будет использоваться sudo без пароля (требует настройки NOPASSWD).
          </small>
        </div>

        <!-- Подключение по паролю -->
        <template v-if="connectionMethod === 'password'">
          <div class="form-group">
            <label for="host">IP адрес или домен</label>
            <input
              id="host"
              :key="`host-${resetKey}`"
              v-model="sshConfig.host"
              type="text"
              placeholder="192.168.1.100"
              :disabled="isProcessing"
            />
          </div>

          <div class="form-group">
            <label for="port">SSH порт</label>
            <input
              id="port"
              :key="`port-${resetKey}`"
              v-model.number="sshConfig.port"
              type="number"
              placeholder="22"
              :disabled="isProcessing"
            />
          </div>

          <div class="form-group">
            <label for="rootPassword">Root пароль</label>
            <input
              id="rootPassword"
              :key="`rootPassword-${resetKey}`"
              v-model="sshConfig.password"
              type="password"
              placeholder="Введите root пароль"
              :disabled="isProcessing"
            />
            <small style="color: #86868b; display: block; margin-top: 0.5rem;">
              Подключение будет выполнено по паролю root для первоначальной настройки
            </small>
          </div>
        </template>

        <!-- Информация о загруженной конфигурации -->
        <div v-if="connectionMethod === 'key' && sshConfigFromHostname" class="form-group">
          <div class="alert alert-success">
            <strong>Конфигурация загружена:</strong><br>
            Host: {{ sshConfig.host }}:{{ sshConfig.port }}<br>
            User: {{ sshConfig.username }}<br>
            Key: {{ sshHostname }}
          </div>
        </div>

        <div style="display: flex; gap: 1rem; margin-top: 1rem;">
          <button 
            @click="testConnection" 
            :disabled="isProcessing || !canTestConnection"
          >
            {{ connectionMethod === 'key' ? 'Проверить подключение (SSH ключ)' : 'Проверить подключение' }}
          </button>
          
          <button 
            v-if="connectionMethod === 'key' && canTestConnection"
            @click="skipToDockerSetup"
            :disabled="isProcessing"
            class="btn-secondary"
          >
            Пропустить начальную настройку → Docker Swarm
          </button>
        </div>
      </div>

      <!-- Шаг 2: Базовая настройка -->
      <div v-if="currentStep === 2" class="card">
        <h2>Шаг 2: Базовая настройка сервера</h2>

        <div class="form-group">
          <label for="username">Имя нового пользователя</label>
          <input
            id="username"
            :key="`username-${resetKey}`"
            v-model="setupConfig.new_username"
            type="text"
            placeholder="admin"
            :disabled="isProcessing"
          />
        </div>

        <div class="form-group">
          <label for="userPassword">Пароль нового пользователя</label>
          <input
            id="userPassword"
            :key="`userPassword-${resetKey}`"
            v-model="setupConfig.new_user_password"
            type="password"
            placeholder="Введите пароль"
            :disabled="isProcessing"
          />
        </div>

        <div class="form-group">
          <label for="sshHostname">Имя SSH хоста (для локального подключения)</label>
          <input
            id="sshHostname"
            :key="`sshHostname2-${resetKey}`"
            v-model="sshHostname"
            type="text"
            placeholder="my-server"
            :disabled="isProcessing || !!sshKeyPair"
          />
          <small style="color: #86868b; display: block; margin-top: 0.5rem;">
            После настройки можно будет подключиться через: <code>ssh {{ sshHostname || 'имя_хоста' }}</code>
          </small>
        </div>

        <div v-if="keyGenerationError" class="form-group">
          <div class="alert alert-error">
            {{ keyGenerationError }}
          </div>
        </div>

        <div v-if="keyGenerationStatus && !sshKeyPair" class="form-group">
          <div class="alert alert-info">
            {{ keyGenerationStatus }}
          </div>
        </div>

        <div v-if="sshKeyPair" class="form-group">
          <div class="alert alert-success">
            <strong>✓ SSH ключ сгенерирован успешно (без пароля):</strong><br>
            <small style="font-family: monospace; word-break: break-all;">
              {{ sshKeyPair.public_key.substring(0, 80) }}...
            </small>
          </div>
        </div>

        <div v-if="setupProgress.length > 0" class="form-group">
          <div class="progress-bar">
            <div
              class="progress-fill"
              :style="{ width: `${lastProgress}%` }"
            ></div>
          </div>
          <div class="log" style="max-height: 400px; overflow-y: auto;">
            <div
              v-for="(entry, index) in setupProgress"
              :key="index"
              :class="['log-entry', entry.success ? 'success' : 'info']"
              style="margin-bottom: 0.5rem; padding: 0.5rem; border-left: 3px solid #007AFF; background: #f5f5f5; border-radius: 4px;"
            >
              <div style="font-weight: bold; margin-bottom: 0.25rem;">
                [{{ entry.step }}] {{ entry.message }}
              </div>
              <div v-if="entry.command" style="font-size: 0.85rem; color: #666; font-family: monospace; margin-top: 0.25rem;">
                <strong>Команда:</strong> {{ entry.command }}
              </div>
              <div v-if="entry.output" style="font-size: 0.8rem; color: #333; font-family: monospace; margin-top: 0.5rem; white-space: pre-wrap; background: #fff; padding: 0.5rem; border-radius: 3px; max-height: 200px; overflow-y: auto;">
                {{ entry.output }}
              </div>
            </div>
          </div>
        </div>

        <div style="display: flex; gap: 1rem;">
          <button @click="generateKey" :disabled="isProcessing || !!sshKeyPair">
            Сгенерировать SSH ключ
          </button>
          <button
            @click="startSetup"
            :disabled="isProcessing || !canStartSetup"
            class="btn-secondary"
          >
            Начать настройку
          </button>
          <button @click="currentStep = 1" :disabled="isProcessing">
            Назад
          </button>
        </div>
      </div>

      <!-- Шаг 3: Docker Swarm -->
      <div v-if="currentStep === 3" class="card">
        <h2>Шаг 3: Установка Docker Swarm</h2>

        <div v-if="dockerProgress.length > 0" class="form-group">
          <div class="progress-bar">
            <div
              class="progress-fill"
              :style="{ width: `${lastDockerProgress}%` }"
            ></div>
          </div>
          <div class="log" style="max-height: 400px; overflow-y: auto;">
            <div
              v-for="(entry, index) in dockerProgress"
              :key="index"
              :class="['log-entry', entry.success ? 'success' : 'info']"
              style="margin-bottom: 0.5rem; padding: 0.5rem; border-left: 3px solid #007AFF; background: #f5f5f5; border-radius: 4px;"
            >
              <div style="font-weight: bold; margin-bottom: 0.25rem;">
                [{{ entry.step }}] {{ entry.message }}
              </div>
              <div v-if="entry.command" style="font-size: 0.85rem; color: #666; font-family: monospace; margin-top: 0.25rem;">
                <strong>Команда:</strong> {{ entry.command }}
              </div>
              <div v-if="entry.output" style="font-size: 0.8rem; color: #333; font-family: monospace; margin-top: 0.5rem; white-space: pre-wrap; background: #fff; padding: 0.5rem; border-radius: 3px; max-height: 200px; overflow-y: auto;">
                {{ entry.output }}
              </div>
            </div>
          </div>
        </div>

        <div style="display: flex; gap: 1rem;">
          <button
            @click="installDocker"
            :disabled="isProcessing || dockerInstalled"
            class="btn-secondary"
          >
            Установить Docker Swarm
          </button>
          <button @click="currentStep = 2" :disabled="isProcessing">
            Назад
          </button>
        </div>
      </div>

      <!-- Компонент логов -->
      <div v-if="showLogs" class="card" style="margin-top: 1.5rem; height: 400px;">
        <LogViewer :logs="logs" @clear="logs = []" />
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, nextTick, triggerRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import LogViewer, { type LogEntry } from './components/LogViewer.vue'

interface SshConfig {
  host: string
  port: number
  username: string
  password: string | null
  private_key: string | null
}

interface SshKeyPair {
  private_key: string
  public_key: string
  key_type: string
}

interface SetupConfig {
  ssh: SshConfig
  new_username: string
  new_user_password: string
  ssh_public_key: string
}

interface ProgressEntry {
  step: string
  message: string
  progress: number
  success?: boolean
  command?: string | null
  output?: string | null
}

const currentStep = ref(1)
const isProcessing = ref(false)
const resetKey = ref(0) // Ключ для принудительного пересоздания инпутов
const connectionError = ref('')
const keyGenerationError = ref('')
const keyGenerationStatus = ref('')
const logs = ref<LogEntry[]>([])
const showLogs = ref(false)

const sshConfig = ref<SshConfig>({
  host: '',
  port: 22,
  username: 'root',
  password: null,
  private_key: null,
})

const setupConfig = ref<SetupConfig>({
  ssh: sshConfig.value,
  new_username: 'admin',
  new_user_password: '',
  ssh_public_key: '',
})

const sshKeyPair = ref<SshKeyPair | null>(null)
const sshHostname = ref('')
const connectionMethod = ref<'password' | 'key'>('password')
const sshConfigFromHostname = ref(false)
const userPasswordForSudo = ref('')
const setupProgress = ref<ProgressEntry[]>([])
const dockerProgress = ref<ProgressEntry[]>([])
const dockerInstalled = ref(false)

const canTestConnection = computed(() => {
  if (connectionMethod.value === 'key') {
    return !!sshHostname.value.trim() && sshConfigFromHostname.value
  } else {
    return sshConfig.value.host && sshConfig.value.port && sshConfig.value.password
  }
})

const canStartSetup = computed(() => {
  return !!(
    setupConfig.value.new_username &&
    setupConfig.value.new_user_password &&
    sshKeyPair.value !== null
  )
})

const lastProgress = computed(() => {
  if (setupProgress.value.length === 0) return 0
  return setupProgress.value[setupProgress.value.length - 1].progress
})

const lastDockerProgress = computed(() => {
  if (dockerProgress.value.length === 0) return 0
  return dockerProgress.value[dockerProgress.value.length - 1].progress
})

// Функция для полного сброса всех настроек
function resetAll(event?: Event) {
  // Предотвращаем всплытие события
  if (event) {
    event.preventDefault()
    event.stopPropagation()
  }
  
  console.log('resetAll вызвана', event)
  addLog('info', '🔄 Кнопка "Сбросить все" нажата...')
  
  if (isProcessing.value) {
    addLog('warning', 'Нельзя сбросить настройки во время выполнения операции')
    return
  }
  
  // Подтверждение перед сбросом (упрощенная версия для Tauri)
  let confirmed = false
  
  try {
    // Пробуем использовать window.confirm (может работать в некоторых случаях)
    if (typeof window !== 'undefined' && window.confirm) {
      confirmed = window.confirm('Вы уверены, что хотите сбросить все настройки? Все данные будут очищены.')
    } else {
      // Если confirm не доступен, просто продолжаем
      confirmed = true
    }
  } catch (e) {
    // Если confirm вызывает ошибку, продолжаем без подтверждения
    console.log('window.confirm не работает, продолжаем без подтверждения:', e)
    confirmed = true
  }
  
  if (!confirmed) {
    console.log('Пользователь отменил сброс')
    return
  }
  
  console.log('Начинаем сброс настроек...')
  addLog('info', 'Начинаем сброс всех настроек...')
  
  // ВАЖНО: Используем nextTick для гарантии, что все изменения применятся синхронно
  // и Vue обновит DOM правильно
  nextTick(() => {
    try {
      // Сброс шагов
      currentStep.value = 1
      console.log('Шаг сброшен на 1')
      
      // КРИТИЧНО: Обновляем свойства напрямую, чтобы Vue отследил изменения в инпутах
      // v-model привязан к sshConfig.host, поэтому нужно обновить sshConfig.value.host
      sshConfig.value.host = ''
      sshConfig.value.port = 22
      sshConfig.value.username = 'root'
      sshConfig.value.password = null
      sshConfig.value.private_key = null
      console.log('SSH конфигурация обновлена:', {
        host: sshConfig.value.host,
        port: sshConfig.value.port,
        password: sshConfig.value.password
      })
      
      // Обновляем setupConfig свойства напрямую
      setupConfig.value.new_username = 'admin'
      setupConfig.value.new_user_password = ''
      setupConfig.value.ssh_public_key = ''
      // Обновляем ссылку на sshConfig
      setupConfig.value.ssh = sshConfig.value
      console.log('Setup конфигурация обновлена:', {
        new_username: setupConfig.value.new_username,
        new_user_password: setupConfig.value.new_user_password
      })
      
      // Сброс SSH ключей
      sshKeyPair.value = null
      sshHostname.value = ''
      connectionMethod.value = 'password'
      sshConfigFromHostname.value = false
      userPasswordForSudo.value = ''
      console.log('SSH ключи сброшены')
      
      // Сброс прогрессов
      setupProgress.value = []
      dockerProgress.value = []
      dockerInstalled.value = false
      console.log('Прогрессы сброшены')
      
      // Сброс ошибок
      connectionError.value = ''
      keyGenerationError.value = ''
      keyGenerationStatus.value = ''
      console.log('Ошибки сброшены')
      
      // Очистка логов
      logs.value = []
      console.log('Логи очищены')
      
      // Сброс флагов обработки
      isProcessing.value = false
      console.log('Флаги обработки сброшены')
      
      // КРИТИЧНО: Увеличиваем resetKey для принудительного пересоздания всех инпутов
      // Это гарантирует, что Vue пересоздаст инпуты с новыми значениями
      resetKey.value++
      console.log('resetKey увеличен до:', resetKey.value)
      
      // Еще один nextTick для гарантии обновления DOM после всех изменений
      nextTick(() => {
        addLog('success', '✅ Все настройки сброшены. Можно начать настройку заново.')
        console.log('=== ФИНАЛЬНАЯ ПРОВЕРКА ПОСЛЕ СБРОСА ===')
        console.log('currentStep:', currentStep.value)
        console.log('sshConfig.value.host:', sshConfig.value.host)
        console.log('sshConfig.value.port:', sshConfig.value.port)
        console.log('sshConfig.value.password:', sshConfig.value.password)
        console.log('setupConfig.value.new_username:', setupConfig.value.new_username)
        console.log('setupConfig.value.new_user_password:', setupConfig.value.new_user_password)
        console.log('sshHostname.value:', sshHostname.value)
        console.log('connectionMethod.value:', connectionMethod.value)
        console.log('resetKey:', resetKey.value)
      })
    } catch (error: any) {
      console.error('Ошибка при сбросе настроек:', error)
      addLog('error', `Ошибка при сбросе настроек: ${error?.message || error}`)
    }
  })
}

// Функция для добавления логов
function addLog(level: 'info' | 'success' | 'error' | 'warning', message: string) {
  logs.value.push({
    timestamp: new Date(),
    level,
    message
  })
  // Ограничиваем количество логов (последние 1000)
  if (logs.value.length > 1000) {
    logs.value = logs.value.slice(-1000)
  }
}

async function loadSshConfigFromHostname() {
  if (!sshHostname.value.trim()) {
    sshConfigFromHostname.value = false
    return
  }

  try {
    const config = await invoke<[string, number, string, string] | null>(
      'get_ssh_config_from_hostname',
      { hostname: sshHostname.value.trim() }
    )

    if (config) {
      const [host, port, username, privateKey] = config
      sshConfig.value = {
        host,
        port,
        username,
        password: null,
        private_key: privateKey,
      }
      sshConfigFromHostname.value = true
      addLog('success', `SSH конфигурация загружена для хоста: ${sshHostname.value.trim()}`)
    } else {
      sshConfigFromHostname.value = false
      addLog('warning', `SSH конфигурация для хоста '${sshHostname.value.trim()}' не найдена в ~/.ssh/config`)
    }
  } catch (error: any) {
    sshConfigFromHostname.value = false
    addLog('error', `Ошибка загрузки SSH конфигурации: ${error.message || error}`)
  }
}

async function testConnection() {
  if (!canTestConnection.value) return

  isProcessing.value = true
  connectionError.value = ''

  if (connectionMethod.value === 'key' && !sshConfigFromHostname.value) {
    await loadSshConfigFromHostname()
    if (!sshConfigFromHostname.value) {
      isProcessing.value = false
      return
    }
  }

  const connectionInfo = connectionMethod.value === 'key' 
    ? `${sshConfig.value.host}:${sshConfig.value.port} (SSH ключ)`
    : `${sshConfig.value.host}:${sshConfig.value.port}`
  
  addLog('info', `Проверка подключения к ${connectionInfo}...`)

  try {
    const config = {
      host: sshConfig.value.host,
      port: sshConfig.value.port,
      username: sshConfig.value.username,
      password: sshConfig.value.password,
      private_key: sshConfig.value.private_key,
    }

    const result = await invoke<{ success: boolean; stdout: string; stderr: string }>(
      'test_connection',
      { config }
    )

    if (result.success) {
      connectionError.value = ''
      if (connectionMethod.value === 'key') {
        // При подключении по ключу пропускаем шаг 2 (начальная настройка)
        currentStep.value = 3
        addLog('success', `Подключение к ${sshConfig.value.host} успешно установлено (SSH ключ)`)
        addLog('info', 'Начальная настройка пропущена. Можно перейти к установке Docker Swarm.')
      } else {
        currentStep.value = 2
        setupConfig.value.ssh = { ...sshConfig.value }
        addLog('success', `Подключение к ${sshConfig.value.host} успешно установлено`)
      }
    } else {
      const errorMsg = `Ошибка: ${result.stderr || 'Неизвестная ошибка'}`
      connectionError.value = errorMsg
      addLog('error', errorMsg)
    }
  } catch (error: any) {
    const errorMsg = `Ошибка подключения: ${error.message || error}`
    connectionError.value = errorMsg
    addLog('error', errorMsg)
  } finally {
    isProcessing.value = false
  }
}

async function skipToDockerSetup() {
  if (!sshHostname.value.trim()) {
    addLog('error', 'Укажите имя SSH хоста')
    return
  }

  await loadSshConfigFromHostname()
  if (!sshConfigFromHostname.value) {
    addLog('error', 'Не удалось загрузить SSH конфигурацию')
    return
  }

  // Проверяем подключение и переходим к шагу 3
  await testConnection()
}

async function generateKey() {
  if (sshHostname.value.trim()) {
    addLog('info', `Проверка существующего SSH ключа для хоста: ${sshHostname.value.trim()}...`)
  } else {
    addLog('info', 'Начало генерации SSH ключа Ed25519 (без пароля)...')
  }
  isProcessing.value = true
  keyGenerationError.value = ''
  keyGenerationStatus.value = sshHostname.value.trim() 
    ? `Проверка существующего ключа для ${sshHostname.value.trim()}...`
    : 'Генерация SSH ключа Ed25519 (быстро и безопасно)...'

  try {
    // Используем Ed25519 по умолчанию (быстрее и безопаснее RSA)
    // Передаем hostname для проверки существующего ключа
    const keyPair = await invoke<SshKeyPair>('generate_ssh_key', { 
      useEd25519: true,
      hostname: sshHostname.value.trim() || null
    })
    
    sshKeyPair.value = keyPair
    setupConfig.value.ssh_public_key = keyPair.public_key
    
    // Проверяем, был ли это существующий ключ или новый
    if (sshHostname.value.trim()) {
      addLog('success', `SSH ключ для хоста '${sshHostname.value.trim()}' готов (${keyPair.key_type})`)
    }
    
    // Если указано имя хоста, сохраняем ключи локально
    if (sshHostname.value.trim()) {
      keyGenerationStatus.value = 'Сохранение ключей локально...'
      try {
        const result = await invoke<string>('save_ssh_keys_locally', {
          keyPair,
          hostname: sshHostname.value.trim(),
          host: sshConfig.value.host,
          port: sshConfig.value.port,
          username: setupConfig.value.new_username || 'admin',
        })
        addLog('success', result)
        keyGenerationStatus.value = ''
      } catch (error: any) {
        const errorMessage = error.message || error || 'Неизвестная ошибка'
        addLog('warning', `Не удалось сохранить ключи локально: ${errorMessage}`)
        keyGenerationStatus.value = ''
      }
    }
    
    addLog('success', `SSH ключ успешно сгенерирован (тип: ${keyPair.key_type}, без пароля)`)
    addLog('info', `Публичный ключ: ${keyPair.public_key.substring(0, 60)}...`)
  } catch (error: any) {
    const errorMessage = error.message || error || 'Неизвестная ошибка'
    keyGenerationError.value = `Ошибка генерации ключа: ${errorMessage}`
    keyGenerationStatus.value = ''
    addLog('error', `Ошибка генерации SSH ключа: ${errorMessage}`)
  } finally {
    isProcessing.value = false
  }
}

async function startSetup() {
  if (!canStartSetup.value) {
    addLog('warning', 'Не все параметры заполнены для начала настройки')
    return
  }

  addLog('info', 'Начало базовой настройки сервера...')
  isProcessing.value = true
  setupProgress.value = []

  try {
    const config = {
      ssh: {
        host: sshConfig.value.host,
        port: sshConfig.value.port,
        username: sshConfig.value.username,
        password: sshConfig.value.password,
        private_key: null,
      },
      new_username: setupConfig.value.new_username,
      new_user_password: setupConfig.value.new_user_password,
      ssh_public_key: setupConfig.value.ssh_public_key,
    }

    addLog('info', `Создание пользователя: ${setupConfig.value.new_username}`)
    const progress = await invoke<ProgressEntry[]>('setup_server_command', { config })

    setupProgress.value = progress.map((p) => {
      addLog('info', `[${p.step}] ${p.message}`)
      return {
        ...p,
        success: p.step === 'complete' || p.progress === 100,
      }
    })

    if (progress.length > 0 && progress[progress.length - 1].step === 'complete') {
      addLog('success', 'Базовая настройка сервера завершена успешно!')
      
      // Сохраняем ключи локально после успешной настройки, если еще не сохранены
      if (sshKeyPair.value && sshHostname.value.trim()) {
        try {
          const result = await invoke<string>('save_ssh_keys_locally', {
            keyPair: sshKeyPair.value,
            hostname: sshHostname.value.trim(),
            host: sshConfig.value.host,
            port: sshConfig.value.port,
            username: setupConfig.value.new_username,
          })
          addLog('success', result)
        } catch (error: any) {
          addLog('warning', `Не удалось сохранить ключи локально: ${error.message || error}`)
        }
      }
      
      currentStep.value = 3
    }
  } catch (error: any) {
    const errorMsg = `Ошибка настройки: ${error.message || error}`
    addLog('error', errorMsg)
    setupProgress.value.push({
      step: 'error',
      message: errorMsg,
      progress: 0,
      success: false,
    })
  } finally {
    isProcessing.value = false
  }
}

async function installDocker() {
  addLog('info', 'Начало установки Docker Swarm...')
  isProcessing.value = true
  dockerProgress.value = []

  try {
    // Определяем конфигурацию SSH в зависимости от способа подключения
    let userSshConfig: SshConfig
    
    if (connectionMethod.value === 'key') {
      // Подключение по ключу - используем текущую конфигурацию
      userSshConfig = {
        host: sshConfig.value.host,
        port: sshConfig.value.port,
        username: sshConfig.value.username, // Пользователь из SSH config
        password: userPasswordForSudo.value || null, // Пароль для sudo, если нужен
        private_key: sshConfig.value.private_key,
      }
    } else {
      // Подключение по паролю - используем нового пользователя
      userSshConfig = {
        host: sshConfig.value.host,
        port: sshConfig.value.port,
        username: setupConfig.value.new_username,
        password: setupConfig.value.new_user_password,
        private_key: sshKeyPair.value?.private_key || null,
      }
    }

    const progress = await invoke<ProgressEntry[]>('install_docker_swarm_command', {
      sshConfig: userSshConfig,
      username: userSshConfig.username, // Используем имя пользователя из конфигурации
    })

    dockerProgress.value = progress.map((p) => {
      addLog('info', `[${p.step}] ${p.message}`)
      return {
        ...p,
        success: p.step === 'complete' || p.progress === 100,
      }
    })

    if (progress.length > 0 && progress[progress.length - 1].step === 'complete') {
      addLog('success', 'Docker Swarm успешно установлен!')
      dockerInstalled.value = true
    }
  } catch (error: any) {
    const errorMsg = `Ошибка установки Docker: ${error.message || error}`
    addLog('error', errorMsg)
    dockerProgress.value.push({
      step: 'error',
      message: errorMsg,
      progress: 0,
      success: false,
    })
  } finally {
    isProcessing.value = false
  }
}
</script>

