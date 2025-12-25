#!/bin/bash

# Скрипт для запуска приложения с освобождением порта

PORT=1420

echo "Проверка порта $PORT..."

# Находим и убиваем процесс на порту 1420
PID=$(lsof -ti:$PORT)
if [ ! -z "$PID" ]; then
    echo "Найден процесс на порту $PORT (PID: $PID), завершаю..."
    kill -9 $PID 2>/dev/null
    sleep 1
    echo "Порт $PORT освобожден"
else
    echo "Порт $PORT свободен"
fi

# Запускаем приложение
echo "Запуск приложения..."
npm run tauri:dev

