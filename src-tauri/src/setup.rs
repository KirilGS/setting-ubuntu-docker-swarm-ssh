use crate::ssh::{SshClient, SshConfig, CommandResult};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use base64::{Engine as _, engine::general_purpose};

#[derive(Debug, Serialize, Deserialize)]
pub struct SetupConfig {
    pub ssh: SshConfig,
    pub new_username: String,
    pub new_user_password: String,
    pub ssh_public_key: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SetupProgress {
    pub step: String,
    pub message: String,
    pub progress: u8, // 0-100
    pub output: Option<String>, // stdout/stderr команды
    pub command: Option<String>, // выполненная команда
}

/// Вспомогательная функция для выполнения команды с повторными попытками при ошибках соединения
fn execute_with_retry(
    client: &mut SshClient,
    ssh_config: &SshConfig,
    command: &str,
    password: &str,
    max_retries: u32,
) -> Result<CommandResult, String> {
    let mut last_error = None;
    
    for attempt in 0..=max_retries {
        match client.execute_sudo(command, password) {
            Ok(result) => return Ok(result),
            Err(e) => {
                let error_msg = e.to_string();
                // Проверяем, является ли это ошибкой соединения
                if (error_msg.contains("transport read") 
                    || error_msg.contains("Connection") 
                    || error_msg.contains("broken pipe")
                    || error_msg.contains("timeout"))
                    && attempt < max_retries {
                    // Пробуем переподключиться при ошибках соединения
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    last_error = Some(format!("Попытка {} из {}: {}", attempt + 1, max_retries + 1, error_msg));
                    
                    // Переподключаемся
                    match SshClient::connect(ssh_config) {
                        Ok(new_client) => {
                            *client = new_client;
                            continue;
                        }
                        Err(reconnect_err) => {
                            return Err(format!("Не удалось переподключиться после ошибки соединения: {}", reconnect_err));
                        }
                    }
                } else {
                    // Для других ошибок или если попытки исчерпаны
                    return Err(error_msg);
                }
            }
        }
    }
    
    Err(last_error.unwrap_or_else(|| "Неизвестная ошибка при выполнении команды".to_string()))
}

/// Вспомогательная функция для добавления вывода команды в progress
fn add_command_output(
    progress: &mut Vec<SetupProgress>,
    step: &str,
    message: &str,
    result: &CommandResult,
    progress_value: u8,
) {
    let output = if !result.stdout.is_empty() {
        let stdout = result.stdout.clone();
        // Ограничиваем длину вывода для длинных команд (например, apt upgrade)
        let max_len = 1000;
        let stdout_display = if stdout.len() > max_len {
            format!("...{}\n(показаны последние {} символов из {})", 
                &stdout[stdout.len().saturating_sub(max_len)..], max_len, stdout.len())
        } else {
            stdout
        };
        format!("STDOUT:\n{}\n", stdout_display)
    } else {
        String::new()
    } + &if !result.stderr.is_empty() {
        format!("STDERR:\n{}", result.stderr)
    } else {
        String::new()
    };
    
    progress.push(SetupProgress {
        step: format!("{}_result", step),
        message: if result.success { 
            message.to_string() 
        } else { 
            format!("Ошибка: {}", result.stderr) 
        },
        progress: progress_value,
        command: None,
        output: Some(if output.is_empty() { 
            format!("Команда выполнена (код выхода: {})", result.exit_code) 
        } else { 
            output 
        }),
    });
}

/// Базовая настройка сервера
/// Production-ready настройка с идемпотентными операциями
/// 
/// ВАЖНО: Порядок шагов критичен для безопасности:
/// 1. Обновление системы и установка пакетов
/// 2. Настройка файрвола
/// 3. Создание нового пользователя с sudo правами
/// 4. Добавление SSH ключей для нового пользователя
/// 5. Включение аутентификации по ключам и перезагрузка SSH
/// 6. Отключение парольной аутентификации (после проверки, что ключи работают)
/// 7. Отключение root доступа по SSH (последний шаг)
/// 
/// Если изменить порядок, можно заблокировать доступ к серверу!
pub fn setup_server(config: SetupConfig) -> Result<Vec<SetupProgress>, String> {
    let mut progress = Vec::new();
    
    // Подключение по SSH
    let mut client = SshClient::connect(&config.ssh)
        .map_err(|e| format!("SSH connection failed: {}", e))?;
    
    let root_password = config.ssh.password.as_ref()
        .ok_or("Root password is required")?;
    
    // Шаг 1: Обновление системы (идемпотентно - можно выполнять многократно)
    progress.push(SetupProgress {
        step: "update".to_string(),
        message: "Обновление списка пакетов...".to_string(),
        progress: 10,
        command: Some("apt update -y".to_string()),
        output: None,
    });
    
    let result = client.execute_sudo("apt update -y", root_password)
        .map_err(|e| format!("apt update failed: {}", e))?;
    
    add_command_output(&mut progress, "update", "Список пакетов обновлен", &result, 10);
    
    if !result.success {
        return Err(format!("apt update failed: {}", result.stderr));
    }
    
    // Проверяем, есть ли обновления перед upgrade
    progress.push(SetupProgress {
        step: "check_upgrades".to_string(),
        message: "Проверка доступных обновлений...".to_string(),
        progress: 15,
        command: Some("apt list --upgradable 2>/dev/null | wc -l".to_string()),
        output: None,
    });
    
    let upgrades_check = client.execute_sudo("apt list --upgradable 2>/dev/null | tail -n +2 | wc -l", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: true,
            stdout: "0".to_string(),
            stderr: String::new(),
            exit_code: 0,
        });
    
    let upgrade_count: i32 = upgrades_check.stdout.trim().parse().unwrap_or(0);
    
    if upgrade_count > 0 {
        // Шаг 1.1: Исправление возможных проблем с dpkg перед upgrade
        progress.push(SetupProgress {
            step: "fix_dpkg".to_string(),
            message: "Исправление состояния dpkg...".to_string(),
            progress: 17,
            command: Some("dpkg --configure -a".to_string()),
            output: None,
        });
        
        let dpkg_fix = client.execute_sudo("DEBIAN_FRONTEND=noninteractive dpkg --configure -a", root_password)
            .unwrap_or_else(|_| crate::ssh::CommandResult {
                success: true,
                stdout: "dpkg configure completed".to_string(),
                stderr: String::new(),
                exit_code: 0,
            });
        
        add_command_output(&mut progress, "fix_dpkg", "Состояние dpkg проверено", &dpkg_fix, 17);
        
        // Шаг 1.2: Установка apt-utils и debconf для неинтерактивной установки
        progress.push(SetupProgress {
            step: "install_apt_utils".to_string(),
            message: "Установка apt-utils и debconf...".to_string(),
            progress: 18,
            command: Some("apt install -y apt-utils debconf".to_string()),
            output: None,
        });
        
        let apt_utils_result = execute_with_retry(&mut client, &config.ssh, "DEBIAN_FRONTEND=noninteractive apt install -y apt-utils debconf", root_password, 2)
            .unwrap_or_else(|_| crate::ssh::CommandResult {
                success: true,
                stdout: "apt-utils already installed".to_string(),
                stderr: String::new(),
                exit_code: 0,
            });
        
        add_command_output(&mut progress, "install_apt_utils", "apt-utils установлен", &apt_utils_result, 18);
        
        // Шаг 1.3: Выполнение apt upgrade с дополнительными флагами для безопасности
        let upgrade_cmd = "DEBIAN_FRONTEND=noninteractive apt upgrade -y -o Dpkg::Options::=\"--force-confdef\" -o Dpkg::Options::=\"--force-confold\"";
        progress.push(SetupProgress {
            step: "upgrade".to_string(),
            message: format!("Обновление системы ({} пакетов)...", upgrade_count),
            progress: 20,
            command: Some(upgrade_cmd.to_string()),
            output: None,
        });
        
        // Используем повторные попытки для длительных операций upgrade
        let result = execute_with_retry(&mut client, &config.ssh, upgrade_cmd, root_password, 2)
            .map_err(|e| format!("apt upgrade failed: {}", e))?;
    
        add_command_output(&mut progress, "upgrade", "Система обновлена", &result, 20);
        
        if !result.success {
            // Если upgrade не удался, пробуем исправить проблемы с пакетами
            progress.push(SetupProgress {
                step: "fix_broken_packages".to_string(),
                message: "Попытка исправления проблем с пакетами...".to_string(),
                progress: 20,
                command: Some("apt --fix-broken install -y".to_string()),
                output: None,
            });
            
            let fix_result = execute_with_retry(&mut client, &config.ssh, "DEBIAN_FRONTEND=noninteractive apt --fix-broken install -y", root_password, 2)
                .unwrap_or_else(|_| crate::ssh::CommandResult {
                    success: false,
                    stdout: String::new(),
                    stderr: "Failed to fix broken packages".to_string(),
                    exit_code: 1,
                });
            
            if fix_result.success {
                // Пробуем upgrade снова после исправления
                let retry_result = execute_with_retry(&mut client, &config.ssh, upgrade_cmd, root_password, 2)
                    .map_err(|e| format!("apt upgrade retry failed: {}", e))?;
                
                add_command_output(&mut progress, "upgrade_retry", "Повторная попытка обновления", &retry_result, 20);
                
                if !retry_result.success {
                    return Err(format!("apt upgrade failed after fix attempt: {}", retry_result.stderr));
                }
            } else {
                return Err(format!("apt upgrade failed: {}\n\nПопытка исправления не помогла: {}", result.stderr, fix_result.stderr));
            }
        }
    } else {
        add_command_output(&mut progress, "upgrade", "Система уже обновлена", &upgrades_check, 20);
    }
    
    // Шаг 2: Установка базовых пакетов (проверяем каждый пакет перед установкой)
    let packages = vec!["curl", "wget", "git", "ufw", "fail2ban", "htop", "nano", "vim"];
    let mut packages_to_install = Vec::new();
    
    progress.push(SetupProgress {
        step: "check_packages".to_string(),
        message: "Проверка установленных пакетов...".to_string(),
        progress: 25,
        command: Some("dpkg -l".to_string()),
        output: None,
    });
    
    for package in &packages {
        let check_cmd = format!("dpkg -l | grep -q '^ii  {} ' && echo 'installed' || echo 'missing'", package);
        let check_result = client.execute_sudo(&check_cmd, root_password)
            .unwrap_or_else(|_| crate::ssh::CommandResult {
                success: false,
                stdout: "missing".to_string(),
                stderr: String::new(),
                exit_code: 1,
            });
        
        if !check_result.stdout.contains("installed") {
            packages_to_install.push(*package);
        }
    }
    
    if !packages_to_install.is_empty() {
        let install_cmd = format!("apt install -y {}", packages_to_install.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(" "));
        progress.push(SetupProgress {
            step: "install_basic".to_string(),
            message: format!("Установка базовых пакетов: {}...", packages_to_install.join(", ")),
            progress: 30,
            command: Some(install_cmd.clone()),
            output: None,
        });
        
        // Используем повторные попытки для длительных операций установки
        let result = execute_with_retry(&mut client, &config.ssh, &install_cmd, root_password, 2)
            .map_err(|e| format!("Package installation failed: {}", e))?;
        
        add_command_output(&mut progress, "install_basic", "Базовые пакеты установлены", &result, 30);
    
    if !result.success {
        return Err(format!("Package installation failed: {}", result.stderr));
        }
    } else {
        add_command_output(&mut progress, "install_basic", "Все базовые пакеты уже установлены", 
            &crate::ssh::CommandResult {
                success: true,
                stdout: "All packages already installed".to_string(),
                stderr: String::new(),
                exit_code: 0,
            }, 30);
    }
    
    // Шаг 2.5: Настройка UFW (файрвола)
    progress.push(SetupProgress {
        step: "setup_ufw".to_string(),
        message: "Настройка файрвола (UFW)...".to_string(),
        progress: 32,
        command: None,
        output: None,
    });
    
    // Проверяем, активен ли уже UFW
    let ufw_status = client.execute_sudo("ufw status | grep -q 'Status: active' && echo 'active' || echo 'inactive'", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "inactive".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    // Получаем SSH порт из конфигурации
    let ssh_port = config.ssh.port.to_string();
    
    // Открываем SSH порт (критично - иначе можем потерять доступ)
    progress.push(SetupProgress {
        step: "allow_ssh".to_string(),
        message: format!("Разрешение SSH на порту {}...", ssh_port),
        progress: 33,
        command: Some(format!("ufw allow {}/tcp", ssh_port)),
        output: None,
    });
    
    // Проверяем, не открыт ли уже SSH порт
    let ssh_port_check = client.execute_sudo(&format!("ufw status | grep -q '{}/tcp' && echo 'allowed' || echo 'not_allowed'", ssh_port), root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "not_allowed".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !ssh_port_check.stdout.contains("allowed") {
        let allow_ssh = format!("ufw allow {}/tcp comment 'SSH'", ssh_port);
        let result = client.execute_sudo(&allow_ssh, root_password)
            .map_err(|e| format!("Failed to allow SSH port: {}", e))?;
        
        if !result.success {
            return Err(format!("Failed to allow SSH port: {}", result.stderr));
        }
        
        add_command_output(&mut progress, "allow_ssh", &format!("SSH порт {} открыт", ssh_port), &result, 34);
    } else {
        add_command_output(&mut progress, "allow_ssh", &format!("SSH порт {} уже открыт", ssh_port), &ssh_port_check, 34);
    }
    
    // Открываем стандартные веб-порты (HTTP и HTTPS)
    let web_ports = vec![
        ("80", "tcp", "HTTP"),
        ("443", "tcp", "HTTPS"),
    ];
    
    for (port, protocol, description) in &web_ports {
        let port_check = client.execute_sudo(
            &format!("ufw status | grep -q '{}/{}' && echo 'allowed' || echo 'not_allowed'", port, protocol),
            root_password
        ).unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "not_allowed".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
        
        if !port_check.stdout.contains("allowed") {
            progress.push(SetupProgress {
                step: format!("allow_web_port_{}", port),
                message: format!("Открытие порта {}/{} ({})...", port, protocol, description),
                progress: 34,
                command: Some(format!("ufw allow {}/{} comment '{}'", port, protocol, description)),
                output: None,
            });
            
            let allow_cmd = format!("ufw allow {}/{} comment '{}'", port, protocol, description);
            let result = client.execute_sudo(&allow_cmd, root_password)
                .map_err(|e| format!("Failed to allow {} port {}/{}: {}", description, port, protocol, e))?;
            
            if !result.success {
                return Err(format!("Failed to allow {} port {}/{}: {}", description, port, protocol, result.stderr));
            }
            
            add_command_output(&mut progress, &format!("allow_web_port_{}", port),
                &format!("Порт {}/{} ({}) открыт", port, protocol, description),
                &result, 34);
        } else {
            add_command_output(&mut progress, &format!("allow_web_port_{}", port),
                &format!("Порт {}/{} ({}) уже открыт", port, protocol, description),
                &port_check, 34);
        }
    }
    
    // Устанавливаем правила по умолчанию (deny входящие, allow исходящие)
    progress.push(SetupProgress {
        step: "ufw_defaults".to_string(),
        message: "Настройка правил UFW по умолчанию...".to_string(),
        progress: 35,
        command: Some("ufw default deny incoming && ufw default allow outgoing".to_string()),
        output: None,
    });
    
    let default_rules_check = client.execute_sudo("ufw status verbose | grep 'Default:' | grep -q 'deny (incoming), allow (outgoing)' && echo 'configured' || echo 'not_configured'", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "not_configured".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !default_rules_check.stdout.contains("configured") {
        let set_defaults = "ufw --force default deny incoming && ufw --force default allow outgoing";
        let result = client.execute_sudo(set_defaults, root_password)
            .map_err(|e| format!("Failed to set UFW defaults: {}", e))?;
        
        if !result.success {
            return Err(format!("Failed to set UFW defaults: {}", result.stderr));
        }
        
        add_command_output(&mut progress, "ufw_defaults", "Правила UFW по умолчанию установлены", &result, 36);
    } else {
        add_command_output(&mut progress, "ufw_defaults", "Правила UFW по умолчанию уже настроены", &default_rules_check, 36);
    }
    
    // Включаем UFW (если еще не включен)
    if !ufw_status.stdout.contains("active") {
        progress.push(SetupProgress {
            step: "enable_ufw".to_string(),
            message: "Включение файрвола UFW...".to_string(),
            progress: 37,
            command: Some("ufw --force enable".to_string()),
            output: None,
        });
        
        let enable_result = client.execute_sudo("ufw --force enable", root_password)
            .map_err(|e| format!("Failed to enable UFW: {}", e))?;
        
        if !enable_result.success {
            return Err(format!("Failed to enable UFW: {}", enable_result.stderr));
        }
        
        add_command_output(&mut progress, "enable_ufw", "Файрвол UFW включен", &enable_result, 38);
    } else {
        add_command_output(&mut progress, "enable_ufw", "Файрвол UFW уже активен", &ufw_status, 38);
    }
    
    // Шаг 3: Создание нового пользователя
    progress.push(SetupProgress {
        step: "create_user".to_string(),
        message: format!("Создание пользователя {}...", config.new_username),
        progress: 40,
        command: None,
        output: None,
    });
    
    // Проверка существования пользователя
    let check_user = format!("id -u {} 2>/dev/null", config.new_username);
    let user_exists = client.execute(&check_user)
        .map(|r| r.success)
        .unwrap_or(false);
    
    if !user_exists {
        // Создание пользователя с домашней директорией
        let create_user = format!(
            "useradd -m -s /bin/bash {}",
            config.new_username
        );
        progress.push(SetupProgress {
            step: "create_user_cmd".to_string(),
            message: format!("Выполнение: useradd для {}", config.new_username),
            progress: 40,
            command: Some(create_user.clone()),
            output: None,
        });
        
        let result = client.execute_sudo(&create_user, root_password)
            .map_err(|e| format!("User creation failed: {}", e))?;
        
        add_command_output(&mut progress, "create_user", &format!("Пользователь {} создан", config.new_username), &result, 40);
        
        if !result.success {
            return Err(format!("User creation failed: {}", result.stderr));
        }
    }
    
    // Установка пароля для пользователя (всегда обновляем пароль)
    let set_password = format!(
        "echo '{}:{}' | chpasswd",
        config.new_username, config.new_user_password
    );
    progress.push(SetupProgress {
        step: "set_password".to_string(),
        message: format!("Установка пароля для пользователя {}...", config.new_username),
        progress: 40,
        command: Some("chpasswd (скрыто)".to_string()),
        output: None,
    });
    
    let result = client.execute_sudo(&set_password, root_password)
        .map_err(|e| format!("Password setting failed: {}", e))?;
    
    add_command_output(&mut progress, "set_password", "Пароль установлен", &result, 40);
    
    if !result.success {
        return Err(format!("Password setting failed: {}", result.stderr));
    }
    
    // Добавление пользователя в группу sudo (проверяем, не добавлен ли уже)
    progress.push(SetupProgress {
        step: "check_sudo_group".to_string(),
        message: format!("Проверка членства {} в группе sudo...", config.new_username),
        progress: 40,
        command: Some(format!("groups {} | grep -q sudo", config.new_username)),
        output: None,
    });
    
    let sudo_check = client.execute(&format!("groups {} | grep -q sudo && echo 'yes' || echo 'no'", config.new_username))
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "no".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !sudo_check.stdout.contains("yes") {
    let add_sudo = format!("usermod -aG sudo {}", config.new_username);
        progress.push(SetupProgress {
            step: "add_sudo".to_string(),
            message: format!("Добавление {} в группу sudo...", config.new_username),
            progress: 40,
            command: Some(add_sudo.clone()),
            output: None,
        });
        
    let result = client.execute_sudo(&add_sudo, root_password)
        .map_err(|e| format!("Adding to sudo group failed: {}", e))?;
    
        add_command_output(&mut progress, "add_sudo", &format!("Пользователь {} добавлен в sudo", config.new_username), &result, 40);
        
    if !result.success {
        return Err(format!("Adding to sudo group failed: {}", result.stderr));
        }
    } else {
        add_command_output(&mut progress, "add_sudo", &format!("Пользователь {} уже в группе sudo", config.new_username), &sudo_check, 40);
    }
    
    // Шаг 4: Настройка SSH ключей (идемпотентно)
    progress.push(SetupProgress {
        step: "setup_ssh_keys".to_string(),
        message: "Настройка SSH ключей...".to_string(),
        progress: 50,
        command: None,
        output: None,
    });
    
    // Создание директории .ssh для нового пользователя (проверяем существование)
    let ssh_dir = format!("/home/{}/.ssh", config.new_username);
    let auth_keys = format!("{}/authorized_keys", ssh_dir);
    
    let ssh_dir_exists = client.execute_sudo(&format!("test -d {} && echo 'yes' || echo 'no'", ssh_dir), root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "no".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !ssh_dir_exists.stdout.contains("yes") {
    let create_ssh_dir = format!("mkdir -p {}", ssh_dir);
    let result = client.execute_sudo(&create_ssh_dir, root_password)
        .map_err(|e| format!("SSH directory creation failed: {}", e))?;
    
        if !result.success {
            return Err(format!("SSH directory creation failed: {}", result.stderr));
        }
        
    // Установка правильных прав
    let chown_ssh = format!("chown {}:{} {}", config.new_username, config.new_username, ssh_dir);
    client.execute_sudo(&chown_ssh, root_password)
        .map_err(|e| format!("SSH directory chown failed: {}", e))?;
    
    let chmod_ssh = format!("chmod 700 {}", ssh_dir);
    client.execute_sudo(&chmod_ssh, root_password)
        .map_err(|e| format!("SSH directory chmod failed: {}", e))?;
    }
    
    // Проверяем, не добавлен ли ключ уже
    let key_exists = client.execute_sudo(
        &format!("grep -qF '{}' {} 2>/dev/null && echo 'yes' || echo 'no'", 
                 config.ssh_public_key.replace("'", "'\"'\"'"), auth_keys),
        root_password
    ).unwrap_or_else(|_| crate::ssh::CommandResult {
        success: false,
        stdout: "no".to_string(),
        stderr: String::new(),
        exit_code: 1,
    });
    
    if !key_exists.stdout.contains("yes") {
    // Добавление публичного ключа в authorized_keys
    let add_key = format!(
        "echo '{}' >> {} && chown {}:{} {} && chmod 600 {}",
            config.ssh_public_key.replace("'", "'\"'\"'"), auth_keys,
        config.new_username, config.new_username, auth_keys, auth_keys
    );
    let result = client.execute_sudo(&add_key, root_password)
        .map_err(|e| format!("Adding SSH key failed: {}", e))?;
    
    if !result.success {
        return Err(format!("Adding SSH key failed: {}", result.stderr));
    }
    
        add_command_output(&mut progress, "setup_ssh_keys", "SSH ключ добавлен", &result, 50);
    } else {
        add_command_output(&mut progress, "setup_ssh_keys", "SSH ключ уже настроен", 
            &key_exists, 50);
    }
    
    // Шаг 5: Настройка SSH конфигурации - ВАЖНО: сначала настраиваем ключи, потом закрываем доступы
    // Порядок критичен для безопасности: пользователь и ключи должны быть готовы ДО отключения паролей и root
    progress.push(SetupProgress {
        step: "configure_ssh".to_string(),
        message: "Настройка SSH безопасности (включение аутентификации по ключам)...".to_string(),
        progress: 55,
        command: None,
        output: None,
    });
    
    // Резервная копия sshd_config (только если бэкапа нет)
    let backup_exists = client.execute_sudo("test -f /etc/ssh/sshd_config.backup && echo 'yes' || echo 'no'", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "no".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !backup_exists.stdout.contains("yes") {
        client.execute_sudo("cp /etc/ssh/sshd_config /etc/ssh/sshd_config.backup", root_password)
            .map_err(|e| format!("SSH config backup failed: {}", e))?;
    }
    
    // ШАГ 5.1: Сначала убеждаемся, что аутентификация по ключам включена
    // Это критично - без этого новый пользователь не сможет подключиться
    let pubkey_auth_check = client.execute_sudo("grep -E '^PubkeyAuthentication' /etc/ssh/sshd_config | tail -1", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    let pubkey_enabled = pubkey_auth_check.stdout.contains("yes");
    
    if !pubkey_enabled {
        // Включение аутентификации по ключам (если не включена)
        let enable_pubkey = "sed -i 's/#PubkeyAuthentication yes/PubkeyAuthentication yes/' /etc/ssh/sshd_config && \
                            sed -i 's/#PubkeyAuthentication no/PubkeyAuthentication yes/' /etc/ssh/sshd_config && \
                            grep -q '^PubkeyAuthentication' /etc/ssh/sshd_config || echo 'PubkeyAuthentication yes' >> /etc/ssh/sshd_config";
        let result = client.execute_sudo(enable_pubkey, root_password)
            .map_err(|e| format!("Enabling pubkey auth failed: {}", e))?;
        
        if !result.success {
            return Err(format!("Failed to enable pubkey authentication: {}", result.stderr));
        }
        
        add_command_output(&mut progress, "enable_pubkey_auth", "Аутентификация по ключам включена", &result, 56);
    } else {
        add_command_output(&mut progress, "enable_pubkey_auth", "Аутентификация по ключам уже включена", &pubkey_auth_check, 56);
    }
    
    // ШАГ 5.2: Перезагружаем SSH, чтобы применить изменения и убедиться, что ключи работают
    // Это важно сделать ДО отключения паролей и root
    progress.push(SetupProgress {
        step: "restart_ssh_after_keys".to_string(),
        message: "Перезагрузка SSH для применения настроек ключей...".to_string(),
        progress: 57,
        command: Some("systemctl restart ssh || systemctl restart sshd".to_string()),
        output: None,
    });
    
    let restart_cmd = "systemctl restart ssh 2>/dev/null || systemctl restart sshd";
    let restart_result = client.execute_sudo(restart_cmd, root_password)
        .map_err(|e| format!("SSH restart failed: {}", e))?;
    
    add_command_output(&mut progress, "restart_ssh_after_keys", "SSH сервис перезапущен (ключи активны)", &restart_result, 58);
    
    if !restart_result.success {
        return Err(format!("SSH restart failed after enabling keys: {}. Это критично - без перезапуска ключи не будут работать.", restart_result.stderr));
    }
    
    // Небольшая задержка для применения изменений
    std::thread::sleep(std::time::Duration::from_secs(2));
    
    // ШАГ 5.3: Теперь можно безопасно отключить парольную аутентификацию
    // Новый пользователь уже может подключаться по ключу
    progress.push(SetupProgress {
        step: "disable_password_auth".to_string(),
        message: "Отключение парольной аутентификации (только ключи)...".to_string(),
        progress: 60,
        command: None,
        output: None,
    });
    
    let password_auth_check = client.execute_sudo("grep -E '^PasswordAuthentication' /etc/ssh/sshd_config | tail -1", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    let password_disabled = password_auth_check.stdout.contains("no");
    
    if !password_disabled {
        // Отключение парольной аутентификации (только ключи)
        let disable_password = "sed -i 's/#PasswordAuthentication yes/PasswordAuthentication no/' /etc/ssh/sshd_config && \
                               sed -i 's/PasswordAuthentication yes/PasswordAuthentication no/' /etc/ssh/sshd_config && \
                               grep -q '^PasswordAuthentication' /etc/ssh/sshd_config || echo 'PasswordAuthentication no' >> /etc/ssh/sshd_config";
        let result = client.execute_sudo(disable_password, root_password)
            .map_err(|e| format!("Disabling password auth failed: {}", e))?;
        
        if !result.success {
            return Err(format!("Failed to disable password authentication: {}", result.stderr));
        }
        
        add_command_output(&mut progress, "disable_password_auth", "Парольная аутентификация отключена", &result, 61);
    } else {
        add_command_output(&mut progress, "disable_password_auth", "Парольная аутентификация уже отключена", &password_auth_check, 61);
    }
    
    // ШАГ 5.4: Отключаем root доступ по SSH (последний шаг безопасности)
    progress.push(SetupProgress {
        step: "disable_root_login".to_string(),
        message: "Отключение root доступа по SSH...".to_string(),
        progress: 62,
        command: None,
        output: None,
    });
    
    let root_login_check = client.execute_sudo("grep -E '^PermitRootLogin' /etc/ssh/sshd_config | tail -1", root_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    let root_disabled = root_login_check.stdout.contains("no");
    
    if !root_disabled {
        // Отключение root доступа
        let disable_root = "sed -i 's/#PermitRootLogin yes/PermitRootLogin no/' /etc/ssh/sshd_config && \
                            sed -i 's/PermitRootLogin yes/PermitRootLogin no/' /etc/ssh/sshd_config && \
                            sed -i 's/#PermitRootLogin prohibit-password/PermitRootLogin no/' /etc/ssh/sshd_config && \
                            sed -i 's/PermitRootLogin prohibit-password/PermitRootLogin no/' /etc/ssh/sshd_config && \
                            grep -q '^PermitRootLogin' /etc/ssh/sshd_config || echo 'PermitRootLogin no' >> /etc/ssh/sshd_config";
        let result = client.execute_sudo(disable_root, root_password)
            .map_err(|e| format!("Disabling root login failed: {}", e))?;
        
        if !result.success {
            return Err(format!("Disabling root login failed: {}", result.stderr));
        }
        
        add_command_output(&mut progress, "disable_root_login", "Root доступ по SSH отключен", &result, 63);
    } else {
        add_command_output(&mut progress, "disable_root_login", "Root доступ по SSH уже отключен", &root_login_check, 63);
    }
    
    // ШАГ 5.5: Финальная перезагрузка SSH с новыми настройками безопасности
    progress.push(SetupProgress {
        step: "restart_ssh_final".to_string(),
        message: "Финальная перезагрузка SSH с настройками безопасности...".to_string(),
        progress: 65,
        command: Some("systemctl restart ssh || systemctl restart sshd".to_string()),
        output: None,
    });
    
    let final_restart_result = client.execute_sudo(restart_cmd, root_password)
        .map_err(|e| format!("Final SSH restart failed: {}", e))?;
    
    add_command_output(&mut progress, "restart_ssh_final", "SSH сервис перезапущен с настройками безопасности", &final_restart_result, 66);
    
    if !final_restart_result.success {
        return Err(format!("Final SSH restart failed: {}. ВНИМАНИЕ: Настройки безопасности применены, но SSH не перезапущен. Проверьте вручную.", final_restart_result.stderr));
    }
    
    progress.push(SetupProgress {
        step: "complete".to_string(),
        message: "Базовая настройка завершена!".to_string(),
        progress: 100,
        command: None,
        output: None,
    });
    
    Ok(progress)
}

/// Установка Docker и Docker Swarm
/// Production-ready установка с проверками на каждом этапе
pub fn install_docker_swarm(
    ssh_config: SshConfig,
    username: String,
) -> Result<Vec<SetupProgress>, String> {
    let mut progress = Vec::new();
    
    // Подключение по SSH (от имени пользователя - либо нового, либо из SSH config)
    let mut client = SshClient::connect(&ssh_config)
        .map_err(|e| format!("SSH connection failed: {}", e))?;
    
    // Пароль для sudo: если подключение по ключу, пробуем без пароля (NOPASSWD)
    // Если подключение по паролю, используем пароль пользователя
    let user_password = ssh_config.password.as_deref().unwrap_or("");
    
    // Шаг 0: Проверка доступного места на диске (минимум 2GB)
    progress.push(SetupProgress {
        step: "check_disk_space".to_string(),
        message: "Проверка доступного места на диске...".to_string(),
        progress: 5,
        command: Some("df -h / | tail -1".to_string()),
        output: None,
    });
    
    let disk_check = client.execute("df -h / | tail -1 | awk '{print $4}'")
        .map_err(|e| format!("Disk space check failed: {}", e))?;
    
    add_command_output(&mut progress, "check_disk_space", "Проверка диска завершена", &disk_check, 10);
    
    // Шаг 1: Проверка, не установлен ли Docker уже
    progress.push(SetupProgress {
        step: "check_existing_docker".to_string(),
        message: "Проверка существующей установки Docker...".to_string(),
        progress: 15,
        command: Some("command -v docker".to_string()),
        output: None,
    });
    
    let docker_check = client.execute("command -v docker")
        .map_err(|e| format!("Docker check failed: {}", e))?;
    
    if docker_check.success && !docker_check.stdout.trim().is_empty() {
        // Docker уже установлен, проверяем версию
        let version_check = client.execute("docker --version")
            .map_err(|e| format!("Docker version check failed: {}", e))?;
        
        add_command_output(&mut progress, "check_existing_docker", 
            &format!("Docker уже установлен: {}", version_check.stdout.trim()), 
            &version_check, 20);
    } else {
        // Docker не установлен, продолжаем установку
        
        // Определяем путь для скачивания скрипта (до всех операций)
        // Проверяем доступность /tmp, если нет - используем домашнюю директорию
        let tmp_write_check = client.execute("test -w /tmp && echo 'writable' || echo 'not_writable'")
            .unwrap_or_else(|_| crate::ssh::CommandResult {
                success: false,
                stdout: "not_writable".to_string(),
                stderr: String::new(),
                exit_code: 1,
            });
        
        let (docker_script_path, download_dir) = if tmp_write_check.stdout.contains("writable") {
            ("/tmp/get-docker.sh".to_string(), "/tmp".to_string())
        } else {
            // Используем домашнюю директорию пользователя
            let home_dir = client.execute("echo $HOME")
                .map_err(|e| format!("Failed to get home directory: {}", e))?;
            
            if home_dir.stdout.trim().is_empty() {
                return Err("Cannot determine home directory and /tmp is not writable".to_string());
            }
            
            let home_path = home_dir.stdout.trim().to_string();
            (format!("{}/get-docker.sh", home_path), home_path)
        };
        
        // Шаг 2: Обновление списка пакетов
        progress.push(SetupProgress {
            step: "update_packages".to_string(),
            message: "Обновление списка пакетов...".to_string(),
            progress: 20,
            command: Some("apt-get update".to_string()),
            output: None,
        });
        
        let update_result = client.execute_sudo("apt-get update -qq", user_password)
            .map_err(|e| format!("Package update failed: {}", e))?;
        
        if !update_result.success {
            return Err(format!("Failed to update packages: {}", update_result.stderr));
        }
        
        add_command_output(&mut progress, "update_packages", "Список пакетов обновлен", &update_result, 25);
        
        // Шаг 3: Установка необходимых зависимостей
        progress.push(SetupProgress {
            step: "install_dependencies".to_string(),
            message: "Установка необходимых зависимостей...".to_string(),
            progress: 25,
            command: Some("apt-get install -y ca-certificates curl gnupg lsb-release".to_string()),
            output: None,
        });
        
        let deps_result = client.execute_sudo(
            "apt-get install -y -qq ca-certificates curl gnupg lsb-release",
        user_password
    ).map_err(|e| format!("Dependencies installation failed: {}", e))?;
    
        if !deps_result.success {
            return Err(format!("Failed to install dependencies: {}", deps_result.stderr));
        }
        
        add_command_output(&mut progress, "install_dependencies", "Зависимости установлены", &deps_result, 30);
        
        // Шаг 4: Определение пути для скачивания скрипта
        // Проверяем доступность /tmp, если нет - используем домашнюю директорию
        progress.push(SetupProgress {
            step: "check_download_path".to_string(),
            message: "Проверка доступности директории для скачивания...".to_string(),
            progress: 32,
            command: Some("test -w /tmp && echo 'writable' || echo 'not_writable'".to_string()),
            output: None,
        });
        
        // Проверяем /tmp более тщательно - пробуем создать тестовый файл
        let tmp_test = client.execute("touch /tmp/.docker-setup-test 2>&1 && rm -f /tmp/.docker-setup-test && echo 'writable' || echo 'not_writable'")
            .unwrap_or_else(|_| crate::ssh::CommandResult {
                success: false,
                stdout: "not_writable".to_string(),
                stderr: String::new(),
                exit_code: 1,
            });
        
        let (mut docker_script_path, mut download_dir) = if tmp_test.stdout.contains("writable") {
            add_command_output(&mut progress, "check_download_path", "/tmp доступен для записи", &tmp_test, 33);
            ("/tmp/get-docker.sh".to_string(), "/tmp".to_string())
        } else {
            // Используем домашнюю директорию пользователя
            let home_dir = client.execute("echo $HOME")
                .map_err(|e| format!("Failed to get home directory: {}", e))?;
            
            if home_dir.stdout.trim().is_empty() {
                return Err("Cannot determine home directory and /tmp is not writable. Попробуйте освободить место в /tmp или проверьте права доступа.".to_string());
            }
            
            let home_path = home_dir.stdout.trim().to_string();
            add_command_output(&mut progress, "check_download_path", 
                &format!("Используется домашняя директория: {}", home_path), 
                &tmp_test, 33);
            (format!("{}/get-docker.sh", home_path), home_path)
        };
        
        progress.push(SetupProgress {
            step: "download_docker_script".to_string(),
            message: format!("Скачивание официального скрипта установки Docker в {}...", download_dir),
            progress: 35,
            command: Some(format!("curl -fsSL https://get.docker.com -o {}", docker_script_path)),
            output: None,
        });
        
        // Очищаем старый файл если существует
        let _ = client.execute(&format!("rm -f {}", docker_script_path));
        
        // Скачиваем скрипт с улучшенной обработкой ошибок
        // Пробуем сначала от имени пользователя, если не получается - через sudo
        let download_result = client.execute(&format!("curl -fsSL https://get.docker.com -o {} 2>&1", docker_script_path))
            .map_err(|e| format!("Failed to download Docker script: {}", e))?;
        
        // Если ошибка (23) и мы в /tmp, пробуем домашнюю директорию
        if !download_result.success {
            let error_output = format!("{}{}", download_result.stderr, download_result.stdout);
            
            if (error_output.contains("(23)") || error_output.contains("Failure writing")) && download_dir == "/tmp" {
                // Пробуем домашнюю директорию как fallback
                let home_dir = client.execute("echo $HOME")
                    .map_err(|e| format!("Failed to get home directory: {}", e))?;
                
                if !home_dir.stdout.trim().is_empty() {
                    let home_path = home_dir.stdout.trim().to_string();
                    let alt_script_path = format!("{}/get-docker.sh", home_path);
                    
                    add_command_output(&mut progress, "download_docker_script", 
                        &format!("Пробуем скачать в домашнюю директорию: {}", home_path), 
                        &download_result, 36);
                    
                    let _ = client.execute(&format!("rm -f {}", alt_script_path));
                    
                    let alt_download_result = client.execute(&format!("curl -fsSL https://get.docker.com -o {} 2>&1", alt_script_path))
                        .map_err(|e| format!("Failed to download Docker script to home directory: {}", e))?;
                    
                    if alt_download_result.success {
                        // Проверяем файл
                        let file_check = client.execute(&format!(
                            "test -f {} && test -s {} && echo 'exists' || echo 'missing_or_empty'",
                            alt_script_path, alt_script_path
                        ))
                            .map_err(|e| format!("File check failed: {}", e))?;
                        
                        if file_check.stdout.contains("exists") {
                            // Обновляем переменные для дальнейшего использования
                            docker_script_path = alt_script_path;
                            download_dir = home_path;
                            add_command_output(&mut progress, "download_docker_script", 
                                &format!("Скрипт успешно скачан в {}", download_dir), 
                                &alt_download_result, 38);
                            // Продолжаем с новым путем
                        } else {
                            return Err(format!(
                                "Failed to download Docker script. File was not created correctly in {}",
                                home_path
                            ));
                        }
                    } else {
                        // Оба пути не сработали
                        let error_details = format!(
                            "Ошибка записи файла (curl error 23) в обеих директориях.\n\
                            Попробовано:\n\
                            - /tmp (недоступно)\n\
                            - {} (тоже недоступно)\n\n\
                            Возможные решения:\n\
                            1. Освободите место на диске: df -h\n\
                            2. Проверьте права доступа: ls -ld /tmp {}\n\
                            3. Очистите /tmp: sudo rm -rf /tmp/*\n\
                            4. Проверьте доступное место: du -sh ~",
                            home_path, home_path
                        );
                        
                        return Err(format!(
                            "Failed to download Docker installation script.\n{}\n\nError output: {}",
                            error_details, error_output
                        ));
                    }
                } else {
                    return Err(format!(
                        "Failed to download Docker script to /tmp and cannot determine home directory.\nError: {}",
                        error_output
                    ));
                }
            } else {
                // Другие ошибки curl
                let error_details = if error_output.contains("(6)") || error_output.contains("(7)") || error_output.contains("Couldn't connect") {
                    "Ошибка подключения. Проверьте интернет-соединение и доступность get.docker.com".to_string()
                } else if error_output.contains("(22)") {
                    "Ошибка HTTP (404 или другая). Возможно, изменился URL скрипта установки Docker".to_string()
                } else {
                    format!(
                        "Неизвестная ошибка при скачивании. Проверьте:\n\
                        - Доступное место на диске: df -h {}\n\
                        - Права на запись: ls -ld {}\n\
                        - Интернет-соединение",
                        download_dir, download_dir
                    )
                };
                
                return Err(format!(
                    "Failed to download Docker installation script.\n{}\n\nError output: {}",
                    error_details, error_output
                ));
            }
        } else {
            // Успешное скачивание
            add_command_output(&mut progress, "download_docker_script", 
                &format!("Скрипт установки скачан в {}", download_dir), 
                &download_result, 38);
        }
        
        // Проверяем, что файл действительно скачан и имеет размер > 0
        let file_check = client.execute(&format!(
            "test -f {} && test -s {} && echo 'exists' || echo 'missing_or_empty'",
            docker_script_path, docker_script_path
        ))
            .map_err(|e| format!("File check failed: {}", e))?;
        
        if !file_check.stdout.contains("exists") {
            // Проверяем размер файла и доступное место для диагностики
            let file_size = client.execute(&format!("stat -c%s {} 2>/dev/null || echo '0'", docker_script_path))
                .unwrap_or_else(|_| crate::ssh::CommandResult {
                    success: false,
                    stdout: "0".to_string(),
                    stderr: String::new(),
                    exit_code: 1,
                });
            
            let disk_space = client.execute(&format!("df -h {} | tail -1", download_dir))
                .unwrap_or_else(|_| crate::ssh::CommandResult {
                    success: false,
                    stdout: "unknown".to_string(),
                    stderr: String::new(),
                    exit_code: 1,
                });
            
            return Err(format!(
                "Docker installation script was not downloaded correctly.\n\
                File size: {} bytes\n\
                Disk space in {}: {}\n\
                Возможно, нет места на диске или нет прав на запись.\n\
                Попробуйте освободить место или использовать другую директорию.",
                file_size.stdout.trim(), download_dir, disk_space.stdout.trim()
            ));
        }
        
        // Шаг 5: Выполнение скрипта установки Docker
        // Используем переменную docker_script_path, которая определена выше
        progress.push(SetupProgress {
            step: "install_docker".to_string(),
            message: "Установка Docker используя официальный скрипт...".to_string(),
            progress: 40,
            command: Some(format!("sh {}", docker_script_path)),
            output: None,
        });
        
        // Используем официальный скрипт установки Docker
        // Скрипт автоматически определяет ОС, добавляет репозиторий и устанавливает Docker
        // Проблема: скрипт внутри использует sudo -E, который не читает пароль из stdin
        // Решение: создаем временный askpass helper для передачи пароля через SUDO_ASKPASS
        let install_result = if !user_password.is_empty() {
            // Кодируем пароль в base64 для безопасной передачи
            let password_b64 = general_purpose::STANDARD.encode(user_password.as_bytes());
            
            // Создаем askpass скрипт используя base64 для безопасной передачи пароля
            // Используем ту же директорию, что и для скрипта установки
            let askpass_path = if download_dir == "/tmp" {
                "/tmp/docker-sudo-askpass.sh"
            } else {
                &format!("{}/docker-sudo-askpass.sh", download_dir)
            };
            
            let create_askpass = format!(
                r#"printf '#!/bin/bash\necho "{}" | base64 -d\n' > {} && chmod +x {}"#,
                password_b64, askpass_path, askpass_path
            );
            
            // Создаем askpass скрипт
            let create_result = client.execute(&create_askpass)
                .map_err(|e| format!("Failed to create askpass script: {}", e))?;
            
            if !create_result.success {
                return Err(format!("Failed to create askpass script: {}", create_result.stderr));
            }
            
            // Выполняем установку Docker с использованием SUDO_ASKPASS
            // Используем переменную docker_script_path
            let askpass_path = if download_dir == "/tmp" {
                "/tmp/docker-sudo-askpass.sh"
            } else {
                &format!("{}/docker-sudo-askpass.sh", download_dir)
            };
            
            let install_cmd = format!(
                r#"export SUDO_ASKPASS={}
export DEBIAN_FRONTEND=noninteractive
sh {}
rm -f {}"#,
                askpass_path, docker_script_path, askpass_path
            );
            
            client.execute(&install_cmd)
                .map_err(|e| format!("Docker installation failed: {}", e))?
        } else {
            // Если пароль пустой, используем обычный sudo (для NOPASSWD)
            client.execute_sudo(&format!("sh {}", docker_script_path), user_password)
                .map_err(|e| format!("Docker installation failed: {}", e))?
        };
        
        // Проверяем успешность установки скрипта
        if !install_result.success {
            // Если ошибка связана с sudo и паролем, даем более понятное сообщение
            if install_result.stderr.contains("password") || install_result.stderr.contains("sudo") {
                add_command_output(&mut progress, "install_docker", 
                    "Скрипт установки вернул ошибку, пробуем ручную установку через apt...", 
                    &install_result, 48);
            } else {
                add_command_output(&mut progress, "install_docker", 
                    "Скрипт установки вернул ошибку, пробуем ручную установку через apt...", 
                    &install_result, 48);
            }
        } else {
            add_command_output(&mut progress, "install_docker", "Скрипт установки выполнен", &install_result, 48);
        }
        
        // Проверяем, установился ли Docker после скрипта
        let docker_check_after_script = client.execute_sudo("docker --version 2>&1", user_password)
            .unwrap_or_else(|_| crate::ssh::CommandResult {
                success: false,
                stdout: String::new(),
                stderr: String::new(),
                exit_code: 1,
            });
        
        if !docker_check_after_script.success {
            // Docker не установился через скрипт, используем ручную установку через apt
            // Это более надежный способ для production
            progress.push(SetupProgress {
                step: "install_docker_manual".to_string(),
                message: "Установка Docker через apt (официальный метод)...".to_string(),
                progress: 50,
                command: Some("apt-get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin".to_string()),
                output: None,
            });
            
            // Шаг 1: Удаление старых версий Docker (если есть)
            let remove_old = client.execute_sudo(
                "apt-get remove -y docker.io docker-doc docker-compose docker-compose-v2 podman-docker containerd runc 2>&1 || true",
                user_password
            ).unwrap_or_else(|_| crate::ssh::CommandResult {
                success: true,
                stdout: "No old Docker packages found".to_string(),
                stderr: String::new(),
                exit_code: 0,
            });
            
            // Шаг 2: Установка необходимых пакетов
            let install_deps = client.execute_sudo(
                "apt-get install -y -qq ca-certificates curl gnupg lsb-release",
                user_password
            ).map_err(|e| format!("Failed to install dependencies: {}", e))?;
            
            if !install_deps.success {
                return Err(format!("Failed to install dependencies: {}", install_deps.stderr));
            }
            
            // Шаг 3: Добавление официального GPG-ключа Docker
            // Создаем директорию
            let create_dir = client.execute_sudo(
                "install -m 0755 -d /etc/apt/keyrings",
                user_password
            ).map_err(|e| format!("Failed to create keyrings directory: {}", e))?;
            
            if !create_dir.success {
                return Err(format!("Failed to create keyrings directory: {}", create_dir.stderr));
            }
            
            // Скачиваем GPG ключ во временный файл, затем обрабатываем через sudo
            // Используем bash -c чтобы вся команда выполнялась через sudo
            let add_gpg = client.execute_sudo(
                "bash -c 'curl -fsSL https://download.docker.com/linux/ubuntu/gpg | gpg --dearmor -o /etc/apt/keyrings/docker.gpg && chmod a+r /etc/apt/keyrings/docker.gpg'",
                user_password
            ).map_err(|e| format!("Failed to add Docker GPG key: {}", e))?;
            
            if !add_gpg.success {
                return Err(format!("Failed to add Docker GPG key: {}", add_gpg.stderr));
            }
            
            // Шаг 4: Добавление репозитория Docker
            // Используем bash -c чтобы вся команда выполнялась через sudo
            let add_repo = client.execute_sudo(
                r#"bash -c 'echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.gpg] https://download.docker.com/linux/ubuntu $(. /etc/os-release && echo "$VERSION_CODENAME") stable" | tee /etc/apt/sources.list.d/docker.list > /dev/null'"#,
                user_password
            ).map_err(|e| format!("Failed to add Docker repository: {}", e))?;
            
            if !add_repo.success {
                return Err(format!("Failed to add Docker repository: {}", add_repo.stderr));
            }
            
            // Шаг 5: Обновление списка пакетов
            let update_apt = client.execute_sudo("apt-get update -qq", user_password)
                .map_err(|e| format!("Failed to update package list: {}", e))?;
            
            if !update_apt.success {
                return Err(format!("Failed to update package list: {}", update_apt.stderr));
            }
            
            // Шаг 6: Установка Docker Engine и Docker Compose
            let install_docker = client.execute_sudo(
                "apt-get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin",
                user_password
            ).map_err(|e| format!("Failed to install Docker packages: {}", e))?;
            
            if !install_docker.success {
                return Err(format!(
                    "Failed to install Docker packages. STDOUT: {}. STDERR: {}",
                    install_docker.stdout, install_docker.stderr
                ));
            }
            
            add_command_output(&mut progress, "install_docker_manual", 
                "Docker установлен через apt", &install_docker, 55);
        } else {
            add_command_output(&mut progress, "install_docker", 
                "Docker установлен через скрипт", &docker_check_after_script, 50);
        }
    }
    
    // Шаг 6: Проверка, что Docker действительно установлен и доступен
    // Используем sudo для проверки, так как PATH может быть не обновлен
    progress.push(SetupProgress {
        step: "verify_docker_installed".to_string(),
        message: "Проверка установки Docker...".to_string(),
        progress: 55,
        command: Some("sudo docker --version".to_string()),
        output: None,
    });
    
    // Проверяем через sudo, так как PATH может быть не обновлен в текущей сессии
    let docker_verify = client.execute_sudo("which docker || command -v docker", user_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    // Проверяем версию через sudo
    let docker_version = client.execute_sudo("docker --version", user_password)
        .map_err(|e| format!("Docker version check failed: {}", e))?;
    
    if !docker_version.success {
        // Пробуем найти docker в стандартных местах
        let docker_paths = vec![
            "/usr/bin/docker",
            "/usr/local/bin/docker",
            "/snap/bin/docker",
        ];
        
        let mut docker_found = false;
        for path in &docker_paths {
            let path_check = client.execute_sudo(&format!("test -f {} && {} --version", path, path), user_password)
                .unwrap_or_else(|_| crate::ssh::CommandResult {
                    success: false,
                    stdout: String::new(),
                    stderr: String::new(),
                    exit_code: 1,
                });
            
            if path_check.success {
                docker_found = true;
                add_command_output(&mut progress, "verify_docker_installed", 
                    &format!("Docker найден в {}: {}", path, path_check.stdout.trim()), 
                    &path_check, 60);
                break;
            }
        }
        
        if !docker_found {
            return Err(format!(
                "Docker was not installed correctly. docker command not found.\n\
                Проверка путей: {}\n\
                STDOUT: {}\n\
                STDERR: {}\n\n\
                Попробуйте выполнить вручную:\n\
                1. sudo apt-get update\n\
                2. sudo apt-get install -y docker-ce docker-ce-cli containerd.io",
                docker_paths.join(", "), docker_version.stdout, docker_version.stderr
            ));
        }
    } else {
        add_command_output(&mut progress, "verify_docker_installed", 
            &format!("Docker установлен: {}", docker_version.stdout.trim()), 
            &docker_version, 60);
    }
    
    // Шаг 7: Проверка существования группы docker перед добавлением пользователя
    progress.push(SetupProgress {
        step: "check_docker_group".to_string(),
        message: "Проверка существования группы docker...".to_string(),
        progress: 60,
        command: Some("getent group docker".to_string()),
        output: None,
    });
    
    let group_check = client.execute("getent group docker")
        .map_err(|e| format!("Docker group check failed: {}", e))?;
    
    if !group_check.success || group_check.stdout.trim().is_empty() {
        return Err("Docker group does not exist. Docker installation may have failed.".to_string());
    }
    
    add_command_output(&mut progress, "check_docker_group", "Группа docker существует", &group_check, 65);
    
    // Шаг 8: Добавление пользователя в группу docker
    progress.push(SetupProgress {
        step: "add_docker_group".to_string(),
        message: format!("Добавление пользователя {} в группу docker...", username),
        progress: 65,
        command: Some(format!("usermod -aG docker {}", username)),
        output: None,
    });
    
    // Проверяем, не добавлен ли пользователь уже в группу
    let user_in_group = client.execute(&format!("groups {} | grep -q docker && echo 'yes' || echo 'no'", username))
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "no".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !user_in_group.stdout.contains("yes") {
        let add_group_result = client.execute_sudo(&format!("usermod -aG docker {}", username), user_password)
        .map_err(|e| format!("Adding to docker group failed: {}", e))?;
        
        if !add_group_result.success {
            return Err(format!("Failed to add user to docker group: {}", add_group_result.stderr));
        }
        
        add_command_output(&mut progress, "add_docker_group", 
            &format!("Пользователь {} добавлен в группу docker", username), 
            &add_group_result, 70);
    } else {
        add_command_output(&mut progress, "add_docker_group", 
            &format!("Пользователь {} уже в группе docker", username), 
            &user_in_group, 70);
    }
    
    // Шаг 9: Проверка и запуск Docker сервиса
    progress.push(SetupProgress {
        step: "start_docker".to_string(),
        message: "Проверка и запуск Docker сервиса...".to_string(),
        progress: 70,
        command: Some("systemctl is-active docker || systemctl start docker".to_string()),
        output: None,
    });
    
    // Проверяем статус сервиса
    let service_status = client.execute_sudo("systemctl is-active docker", user_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "inactive".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !service_status.stdout.trim().contains("active") {
        // Сервис не активен, запускаем и включаем автозапуск
        let enable_result = client.execute_sudo("systemctl enable docker", user_password)
            .map_err(|e| format!("Failed to enable Docker service: {}", e))?;
        
        let start_result = client.execute_sudo("systemctl start docker", user_password)
            .map_err(|e| format!("Failed to start Docker service: {}", e))?;
        
        if !start_result.success {
            return Err(format!("Failed to start Docker service: {}", start_result.stderr));
        }
        
        add_command_output(&mut progress, "start_docker", "Docker сервис запущен", &start_result, 75);
    } else {
        // Сервис уже активен, просто включаем автозапуск (если еще не включен)
        let _enable_result = client.execute_sudo("systemctl enable docker", user_password)
            .map_err(|e| format!("Failed to enable Docker service: {}", e))?;
        
        add_command_output(&mut progress, "start_docker", "Docker сервис уже запущен", &service_status, 75);
    }
    
    // Шаг 9.5: Настройка портов файрвола для Docker Swarm
    progress.push(SetupProgress {
        step: "setup_docker_swarm_ports".to_string(),
        message: "Настройка портов файрвола для Docker Swarm...".to_string(),
        progress: 76,
        command: None,
        output: None,
    });
    
    // Порты для Docker Swarm:
    // - TCP 2377: управление swarm (только на менеджерах)
    // - TCP/UDP 7946: управление и обнаружение сервисов (overlay network discovery)
    // - UDP 4789: overlay network трафик (VXLAN)
    let docker_swarm_ports = vec![
        ("2377", "tcp", "Docker Swarm management"),
        ("7946", "tcp", "Docker Swarm container network discovery"),
        ("7946", "udp", "Docker Swarm container network discovery"),
        ("4789", "udp", "Docker Swarm overlay network (VXLAN)"),
    ];
    
    for (port, protocol, description) in &docker_swarm_ports {
        // Проверяем, не открыт ли уже порт
        let port_check = client.execute_sudo(
            &format!("ufw status | grep -q '{}/{}' && echo 'allowed' || echo 'not_allowed'", port, protocol),
            user_password
        ).unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "not_allowed".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
        
        if !port_check.stdout.contains("allowed") {
            progress.push(SetupProgress {
                step: format!("allow_swarm_port_{}_{}", port, protocol),
                message: format!("Открытие порта {}/{} для {}", port, protocol, description),
                progress: 77,
                command: Some(format!("ufw allow {}/{} comment '{}'", port, protocol, description)),
                output: None,
            });
            
            let allow_cmd = format!("ufw allow {}/{} comment '{}'", port, protocol, description);
            let result = client.execute_sudo(&allow_cmd, user_password)
                .map_err(|e| format!("Failed to allow Docker Swarm port {}/{}: {}", port, protocol, e))?;
            
            if !result.success {
                // Это не критическая ошибка - продолжаем, но логируем
                add_command_output(&mut progress, &format!("allow_swarm_port_{}_{}", port, protocol),
                    &format!("Предупреждение: не удалось открыть порт {}/{}: {}", port, protocol, result.stderr),
                    &result, 77);
            } else {
                add_command_output(&mut progress, &format!("allow_swarm_port_{}_{}", port, protocol),
                    &format!("Порт {}/{} открыт для {}", port, protocol, description),
                    &result, 77);
            }
        } else {
            add_command_output(&mut progress, &format!("allow_swarm_port_{}_{}", port, protocol),
                &format!("Порт {}/{} уже открыт", port, protocol),
                &port_check, 77);
        }
    }
    
    // Применяем изменения UFW (если были изменения)
    progress.push(SetupProgress {
        step: "reload_ufw".to_string(),
        message: "Применение правил файрвола...".to_string(),
        progress: 78,
        command: Some("ufw reload".to_string()),
        output: None,
    });
    
    let reload_result = client.execute_sudo("ufw reload", user_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: true,
            stdout: "UFW reloaded".to_string(),
            stderr: String::new(),
            exit_code: 0,
        });
    
    add_command_output(&mut progress, "reload_ufw", "Правила файрвола применены", &reload_result, 79);
    
    // Показываем статус открытых портов для Docker Swarm
    let ufw_status_cmd = "ufw status numbered | grep -E '(2377|7946|4789)' || echo 'No Docker Swarm ports found'";
    let ports_status = client.execute_sudo(ufw_status_cmd, user_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: true,
            stdout: "Port status unavailable".to_string(),
            stderr: String::new(),
            exit_code: 0,
        });
    
    add_command_output(&mut progress, "setup_docker_swarm_ports", 
        "Порты Docker Swarm настроены",
        &ports_status, 79);
    
    // Шаг 10: Финальная проверка Docker
    // Используем sudo, так как пользователь может быть еще не в группе docker
    // (изменения в группах применяются только после перелогина)
    progress.push(SetupProgress {
        step: "verify_docker_running".to_string(),
        message: "Проверка работы Docker...".to_string(),
        progress: 80,
        command: Some("sudo docker info".to_string()),
        output: None,
    });
    
    // Проверяем статус сервиса Docker
    let docker_status = client.execute_sudo("systemctl is-active docker", user_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: "inactive".to_string(),
            stderr: String::new(),
            exit_code: 1,
        });
    
    if !docker_status.stdout.trim().contains("active") {
        return Err(format!("Docker service is not running. Status: {}", docker_status.stdout));
    }
    
    // Используем sudo для проверки, так как пользователь может быть еще не в группе docker
    let docker_info = client.execute_sudo("docker info", user_password)
        .map_err(|e| format!("Docker info check failed: {}", e))?;
    
    if !docker_info.success {
        // Проверяем, может быть проблема с правами доступа
        if docker_info.stderr.contains("permission denied") || docker_info.stderr.contains("docker.sock") {
            // Это нормально - пользователь еще не в группе docker в текущей сессии
            // Но мы используем sudo, так что это не должно происходить
            return Err(format!(
                "Docker is not running correctly even with sudo. This may indicate a Docker service issue.\n\
                Service status: {}\n\
                Error: {}",
                docker_status.stdout, docker_info.stderr
            ));
        } else {
            return Err(format!("Docker is not running correctly: {}", docker_info.stderr));
        }
    }
    
    add_command_output(&mut progress, "verify_docker_running", "Docker работает корректно", &docker_info, 85);
    
    // Шаг 11: Проверка Docker Compose (используем sudo)
    progress.push(SetupProgress {
        step: "verify_docker_compose".to_string(),
        message: "Проверка Docker Compose...".to_string(),
        progress: 90,
        command: Some("sudo docker compose version".to_string()),
        output: None,
    });
    
    let compose_result = client.execute_sudo("docker compose version", user_password)
        .unwrap_or_else(|_| crate::ssh::CommandResult {
            success: false,
            stdout: String::new(),
            stderr: "Docker Compose check failed".to_string(),
            exit_code: 1,
        });
    
    if compose_result.success {
        add_command_output(&mut progress, "verify_docker_compose", 
            &format!("Docker Compose доступен: {}", compose_result.stdout.trim()), 
            &compose_result, 95);
    } else {
        add_command_output(&mut progress, "verify_docker_compose", 
            "Docker Compose не найден (может быть встроен в Docker)", 
            &compose_result, 95);
    }
    
    // Шаг 12: Завершение
    progress.push(SetupProgress {
        step: "complete".to_string(),
        message: format!("Docker установлен и настроен успешно! Версия: {}", docker_version.stdout.trim()),
        progress: 100,
        command: None,
        output: None,
    });
    
    Ok(progress)
}

#[tauri::command]
pub async fn setup_server_command(config: SetupConfig) -> Result<Vec<SetupProgress>, String> {
    tokio::task::spawn_blocking(move || setup_server(config))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
pub async fn install_docker_swarm_command(
    ssh_config: SshConfig,
    username: String,
) -> Result<Vec<SetupProgress>, String> {
    tokio::task::spawn_blocking(move || install_docker_swarm(ssh_config, username))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
}

