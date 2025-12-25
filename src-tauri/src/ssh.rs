use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use ssh2::Session;
use std::io::prelude::*;
use std::net::TcpStream;
use std::path::PathBuf;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub private_key: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CommandResult {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

pub struct SshClient {
    session: Session,
}

impl SshClient {
    pub fn connect(config: &SshConfig) -> Result<Self> {
        let tcp = TcpStream::connect(format!("{}:{}", config.host, config.port))
            .context("Failed to connect to SSH server")?;
        
        let mut session = Session::new()
            .context("Failed to create SSH session")?;
        
        session.set_tcp_stream(tcp);
        session.handshake()
            .context("SSH handshake failed")?;
        
        // Настройка keepalive для предотвращения разрыва соединения
        // want_reply: true, interval: 30 секунд
        session.set_keepalive(true, 30);
        
        // Аутентификация
        if let Some(ref password) = config.password {
            session.userauth_password(&config.username, password)
                .context("Password authentication failed")?;
        } else if let Some(ref private_key) = config.private_key {
            // Аутентификация по ключу
            // private_key может быть либо путем к файлу, либо содержимым ключа
            let key_content = if PathBuf::from(private_key).exists() {
                // Это путь к файлу
                fs::read_to_string(private_key)
                    .context("Failed to read private key file")?
            } else {
                // Это содержимое ключа
                private_key.clone()
            };
            
            // Создаем временный файл для ключа (ssh2 требует файл)
            use std::env;
            let temp_dir = env::temp_dir();
            let temp_key_path = temp_dir.join(format!("ssh_key_{}", uuid::Uuid::new_v4()));
            fs::write(&temp_key_path, &key_content)
                .context("Failed to write temporary key file")?;
            
            // Устанавливаем правильные права (600)
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = fs::metadata(&temp_key_path)?.permissions();
                perms.set_mode(0o600);
                fs::set_permissions(&temp_key_path, perms)?;
            }
            
            // Аутентификация по ключу (None для публичного ключа, так как он не нужен для ssh2)
            session.userauth_pubkey_file(&config.username, None, &temp_key_path, None)
                .context("Key authentication failed")?;
            
            // Удаляем временный файл после использования
            let _ = fs::remove_file(&temp_key_path);
        } else {
            return Err(anyhow::anyhow!("No authentication method provided"));
        }
        
        if !session.authenticated() {
            return Err(anyhow::anyhow!("SSH authentication failed"));
        }
        
        Ok(SshClient { session })
    }
    
    pub fn execute(&mut self, command: &str) -> Result<CommandResult> {
        let mut channel = self.session.channel_session()
            .context("Failed to open SSH channel")?;
        
        // Объединяем stderr с stdout для упрощения
        channel.handle_extended_data(ssh2::ExtendedData::Merge)?;
        
        channel.exec(command)
            .context("Failed to execute command")?;
        
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        
        // Потоковое чтение для надежности при длительных операциях
        use std::time::{Duration, Instant};
        let timeout = Duration::from_secs(300); // 5 минут таймаут
        let start = Instant::now();
        
        // Читаем данные до тех пор, пока канал не закроется
        // Критично: нужно дождаться EOF перед вызовом wait_close()
        loop {
            if start.elapsed() > timeout {
                return Err(anyhow::anyhow!("Command execution timeout after 5 minutes"));
            }
            
            // Пробуем прочитать stdout
            let mut buffer = vec![0u8; 8192];
            match channel.read(&mut buffer) {
                Ok(0) => {
                    // EOF достигнут, проверяем, закрыт ли канал
                    if channel.eof() {
                        break;
                    }
                    // Если не EOF, продолжаем читать
                }
                Ok(n) => {
                    buffer.truncate(n);
                    stdout.extend_from_slice(&buffer);
                }
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::WouldBlock {
                        // Нет данных сейчас, проверяем stderr
                        let mut stderr_buffer = vec![0u8; 8192];
                        match channel.stderr().read(&mut stderr_buffer) {
                            Ok(0) => {},
                            Ok(n) => {
                                stderr_buffer.truncate(n);
                                stderr.extend_from_slice(&stderr_buffer);
                            }
                            Err(_) => {}
                        }
                        
                        // Проверяем EOF
                        if channel.eof() {
                            // Читаем последние данные из stderr
                            let mut final_stderr = vec![0u8; 8192];
                            while let Ok(n) = channel.stderr().read(&mut final_stderr) {
                                if n == 0 { break; }
                                final_stderr.truncate(n);
                                stderr.extend_from_slice(&final_stderr);
                            }
                            break;
                        }
                        
                        // Небольшая задержка перед следующей попыткой
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    } else {
                        // Другие ошибки - возможно канал закрыт
                        // Проверяем EOF перед выходом
                        if channel.eof() {
                            break;
                        }
                        // Если не EOF, продолжаем
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                }
            }
            
            // Пробуем прочитать stderr
            let mut stderr_buffer = vec![0u8; 8192];
            match channel.stderr().read(&mut stderr_buffer) {
                Ok(0) => {},
                Ok(n) => {
                    stderr_buffer.truncate(n);
                    stderr.extend_from_slice(&stderr_buffer);
                }
                Err(_) => {}
            }
            
            // Проверяем EOF после чтения
            if channel.eof() {
                // Читаем последние данные перед выходом
                let mut final_buffer = vec![0u8; 8192];
                while let Ok(n) = channel.read(&mut final_buffer) {
                    if n == 0 { break; }
                    final_buffer.truncate(n);
                    stdout.extend_from_slice(&final_buffer);
                }
                
                let mut final_stderr = vec![0u8; 8192];
                while let Ok(n) = channel.stderr().read(&mut final_stderr) {
                    if n == 0 { break; }
                    final_stderr.truncate(n);
                    stderr.extend_from_slice(&final_stderr);
                }
                
                break;
            }
        }
        
        // КРИТИЧНО: Дожидаемся закрытия канала перед вызовом wait_close
        // Ждем до 30 секунд, пока канал не закроется полностью
        let wait_timeout = Duration::from_secs(30);
        let wait_start = Instant::now();
        
        while !channel.eof() && wait_start.elapsed() < wait_timeout {
            // Пробуем прочитать оставшиеся данные
            let mut buffer = vec![0u8; 1024];
            match channel.read(&mut buffer) {
                Ok(0) => {
                    if channel.eof() {
                        break;
                    }
                }
                Ok(n) => {
                    buffer.truncate(n);
                    stdout.extend_from_slice(&buffer);
                }
                Err(_) => {}
            }
            
            // Проверяем stderr
            let mut stderr_buffer = vec![0u8; 1024];
            let _ = channel.stderr().read(&mut stderr_buffer);
            
            std::thread::sleep(Duration::from_millis(100));
        }
        
        // Только после того, как канал достиг EOF, вызываем wait_close
        // Если канал не достиг EOF за 30 секунд, все равно пробуем закрыть
        let exit_code = if channel.eof() {
            // Канал закрыт, можно безопасно вызвать wait_close
            channel.wait_close()?;
            channel.exit_status()?
        } else {
            // Канал не закрылся, пробуем получить статус без wait_close
            // Это может быть проблемой, но лучше чем зависание
            channel.exit_status().unwrap_or(1)
        };
        
        Ok(CommandResult {
            success: exit_code == 0,
            stdout: String::from_utf8_lossy(&stdout).to_string(),
            stderr: String::from_utf8_lossy(&stderr).to_string(),
            exit_code,
        })
    }
    
    pub fn execute_sudo(&mut self, command: &str, password: &str) -> Result<CommandResult> {
        // Всегда используем sudo -S для неинтерактивного режима
        // Если пароль пустой, передаем пустую строку (для NOPASSWD)
        // Если пароль указан, используем его
        let sudo_command = format!("echo '{}' | sudo -S {}", password, command);
        self.execute(&sudo_command)
    }
}

#[tauri::command]
pub async fn test_connection(config: SshConfig) -> Result<CommandResult, String> {
    let mut client = SshClient::connect(&config)
        .map_err(|e| format!("Connection failed: {}", e))?;
    
    client.execute("echo 'Connection successful'")
        .map_err(|e| format!("Command execution failed: {}", e))
}

#[tauri::command]
pub async fn execute_command(
    config: SshConfig,
    command: String,
    use_sudo: bool,
    sudo_password: Option<String>,
) -> Result<CommandResult, String> {
    let mut client = SshClient::connect(&config)
        .map_err(|e| format!("Connection failed: {}", e))?;
    
    if use_sudo {
        let password = sudo_password.ok_or("Sudo password required")?;
        client.execute_sudo(&command, &password)
            .map_err(|e| format!("Command execution failed: {}", e))
    } else {
        client.execute(&command)
            .map_err(|e| format!("Command execution failed: {}", e))
    }
}

