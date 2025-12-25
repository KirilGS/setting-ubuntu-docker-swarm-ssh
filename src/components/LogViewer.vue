<template>
  <div class="log-viewer">
    <div class="log-header">
      <h3>Логи</h3>
      <button @click="clearLogs" class="btn-clear" :disabled="logs.length === 0">
        Очистить
      </button>
    </div>
    <div class="log-container" ref="logContainer">
      <div
        v-for="(log, index) in logs"
        :key="index"
        :class="['log-entry', `log-${log.level}`]"
      >
        <span class="log-time">{{ formatTime(log.timestamp) }}</span>
        <span class="log-level">{{ log.level.toUpperCase() }}</span>
        <span class="log-message">{{ log.message }}</span>
      </div>
      <div v-if="logs.length === 0" class="log-empty">
        Логи отсутствуют
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, watch, nextTick } from 'vue'

export interface LogEntry {
  timestamp: Date
  level: 'info' | 'success' | 'error' | 'warning'
  message: string
}

const props = defineProps<{
  logs: LogEntry[]
}>()

const logContainer = ref<HTMLElement | null>(null)

const formatTime = (date: Date) => {
  return date.toLocaleTimeString('ru-RU', {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    fractionalSecondDigits: 3
  })
}

const clearLogs = () => {
  emit('clear')
}

const emit = defineEmits<{
  clear: []
}>()

// Автопрокрутка вниз при новых логах
watch(() => props.logs.length, () => {
  nextTick(() => {
    if (logContainer.value) {
      logContainer.value.scrollTop = logContainer.value.scrollHeight
    }
  })
})
</script>

<style scoped>
.log-viewer {
  background: #1d1d1f;
  border-radius: 8px;
  padding: 1rem;
  height: 100%;
  display: flex;
  flex-direction: column;
}

.log-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin-bottom: 1rem;
  padding-bottom: 0.5rem;
  border-bottom: 1px solid #3a3a3c;
}

.log-header h3 {
  margin: 0;
  color: #f5f5f7;
  font-size: 1rem;
}

.btn-clear {
  background: #3a3a3c;
  color: #f5f5f7;
  border: none;
  padding: 0.5rem 1rem;
  border-radius: 6px;
  font-size: 0.875rem;
  cursor: pointer;
  transition: background 0.2s;
}

.btn-clear:hover:not(:disabled) {
  background: #48484a;
}

.btn-clear:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.log-container {
  flex: 1;
  overflow-y: auto;
  font-family: 'Monaco', 'Menlo', 'Courier New', monospace;
  font-size: 0.75rem;
  line-height: 1.5;
}

.log-entry {
  display: grid;
  grid-template-columns: 80px 60px 1fr;
  gap: 0.75rem;
  padding: 0.5rem;
  margin-bottom: 0.25rem;
  border-radius: 4px;
  word-break: break-word;
}

.log-entry:hover {
  background: rgba(255, 255, 255, 0.05);
}

.log-time {
  color: #86868b;
  font-size: 0.7rem;
}

.log-level {
  font-weight: 600;
  text-transform: uppercase;
  font-size: 0.7rem;
}

.log-message {
  color: #f5f5f7;
}

.log-info {
  border-left: 3px solid #007aff;
}

.log-info .log-level {
  color: #007aff;
}

.log-success {
  border-left: 3px solid #30d158;
}

.log-success .log-level {
  color: #30d158;
}

.log-warning {
  border-left: 3px solid #ff9500;
}

.log-warning .log-level {
  color: #ff9500;
}

.log-error {
  border-left: 3px solid #ff3b30;
}

.log-error .log-level {
  color: #ff3b30;
}

.log-empty {
  color: #86868b;
  text-align: center;
  padding: 2rem;
  font-style: italic;
}

/* Стилизация скроллбара */
.log-container::-webkit-scrollbar {
  width: 8px;
}

.log-container::-webkit-scrollbar-track {
  background: #2a2a2c;
  border-radius: 4px;
}

.log-container::-webkit-scrollbar-thumb {
  background: #48484a;
  border-radius: 4px;
}

.log-container::-webkit-scrollbar-thumb:hover {
  background: #5a5a5c;
}
</style>

