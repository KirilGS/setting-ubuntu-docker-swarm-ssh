use anyhow::{Context, Result};
use ssh_key::PrivateKey;
use ssh_key::private::RsaKeypair;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::env;
use std::io::{BufRead, BufReader};

#[derive(Debug, Serialize, Deserialize)]
pub struct SshKeyPair {
    pub private_key: String,
    pub public_key: String,
    pub key_type: String,
}

/// Генерация SSH ключа Ed25519 БЕЗ ПАРОЛЯ (быстрее и безопаснее RSA)
pub fn generate_ed25519_key() -> Result<SshKeyPair> {
    use ssh_key::rand_core::OsRng;
    use ssh_key::Algorithm;
    
    println!("Начало генерации Ed25519 ключа...");
    
    // Генерация Ed25519 ключа БЕЗ ПАРОЛЯ (passphrase)
    // Ed25519 генерируется намного быстрее RSA и более безопасен
    let mut rng = OsRng;
    
    println!("Создание PrivateKey с алгоритмом Ed25519...");
    let private_key = match PrivateKey::random(&mut rng, Algorithm::Ed25519) {
        Ok(key) => key,
        Err(e) => {
            eprintln!("Детальная ошибка генерации Ed25519 ключа: {:?}", e);
            eprintln!("Полная цепочка ошибок: {:#}", e);
            return Err(anyhow::anyhow!("Failed to generate Ed25519 private key: {}", e));
        }
    };
    
    println!("Получение публичного ключа...");
    // Получение публичного ключа
    let public_key = private_key.public_key();
    
    println!("Конвертация приватного ключа в OpenSSH формат...");
    // Конвертация в OpenSSH формат БЕЗ ПАРОЛЯ
    let private_key_openssh = private_key.to_openssh(ssh_key::LineEnding::LF)
        .context("Failed to convert private key to OpenSSH format")?;
    
    println!("Конвертация публичного ключа в OpenSSH формат...");
    let public_key_openssh = public_key.to_openssh()
        .context("Failed to convert public key to OpenSSH format")?;
    
    println!("Ключ успешно сгенерирован!");
    
    Ok(SshKeyPair {
        private_key: private_key_openssh.to_string(),
        public_key: public_key_openssh.to_string(),
        key_type: "ed25519".to_string(),
    })
}

/// Генерация SSH ключа RSA 4096 бит БЕЗ ПАРОЛЯ (медленнее, но совместимее)
pub fn generate_rsa_key() -> Result<SshKeyPair> {
    use ssh_key::rand_core::OsRng;
    
    println!("Начало генерации RSA ключа 4096 бит (это может занять некоторое время)...");
    
    // Генерация RSA ключа 4096 бит БЕЗ ПАРОЛЯ (passphrase)
    // В ssh-key 0.6 для RSA нужно использовать RsaKeypair::random напрямую
    // с указанием размера ключа (4096 бит)
    let mut rng = OsRng;
    const RSA_KEY_SIZE: usize = 4096;
    
    println!("Генерация RSA keypair (это может занять 10-30 секунд)...");
    let rsa_keypair = RsaKeypair::random(&mut rng, RSA_KEY_SIZE)
        .context("Failed to generate RSA keypair")?;
    
    println!("Преобразование RsaKeypair в PrivateKey...");
    // Преобразуем RsaKeypair в PrivateKey
    let private_key = PrivateKey::from(rsa_keypair);
    
    println!("Получение публичного ключа...");
    // Получение публичного ключа
    let public_key = private_key.public_key();
    
    println!("Конвертация приватного ключа в OpenSSH формат...");
    // Конвертация в OpenSSH формат БЕЗ ПАРОЛЯ
    let private_key_openssh = private_key.to_openssh(ssh_key::LineEnding::LF)
        .context("Failed to convert private key to OpenSSH format")?;
    
    println!("Конвертация публичного ключа в OpenSSH формат...");
    let public_key_openssh = public_key.to_openssh()
        .context("Failed to convert public key to OpenSSH format")?;
    
    println!("RSA ключ успешно сгенерирован!");
    
    Ok(SshKeyPair {
        private_key: private_key_openssh.to_string(),
        public_key: public_key_openssh.to_string(),
        key_type: "rsa".to_string(),
    })
}

/// Сохранение ключевой пары в файлы
pub fn save_key_pair(key_pair: &SshKeyPair, private_path: &Path, public_path: &Path) -> Result<()> {
    // Сохранение приватного ключа
    fs::write(private_path, &key_pair.private_key)
        .context("Failed to write private key")?;
    
    // Установка правильных прав доступа (600)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(private_path)?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(private_path, perms)?;
    }
    
    // Сохранение публичного ключа
    fs::write(public_path, &key_pair.public_key)
        .context("Failed to write public key")?;
    
    Ok(())
}

/// Парсинг SSH config и поиск IdentityFile для указанного хоста
pub fn find_existing_key_for_host(hostname: &str) -> Result<Option<PathBuf>> {
    let home_dir = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .context("Failed to get home directory")?;
    
    let config_path = PathBuf::from(&home_dir).join(".ssh").join("config");
    
    if !config_path.exists() {
        return Ok(None);
    }
    
    let file = fs::File::open(&config_path)
        .context("Failed to open SSH config")?;
    let reader = BufReader::new(file);
    
    let mut in_host_section = false;
    let mut identity_file: Option<String> = None;
    
    for line in reader.lines() {
        let line = line.context("Failed to read SSH config line")?;
        let trimmed = line.trim();
        
        // Пропускаем комментарии и пустые строки
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        
        // Проверяем начало секции Host
        if trimmed.starts_with("Host ") {
            let hosts: Vec<&str> = trimmed[5..].split_whitespace().collect();
            in_host_section = hosts.iter().any(|h| *h == hostname || *h == "*");
            if in_host_section {
                identity_file = None; // Сбрасываем для новой секции
            }
            continue;
        }
        
        // Если мы в нужной секции Host, ищем IdentityFile
        if in_host_section {
            if trimmed.starts_with("IdentityFile ") {
                let path = trimmed[13..].trim();
                // Убираем кавычки если есть
                let path = path.trim_matches('"').trim_matches('\'');
                identity_file = Some(path.to_string());
            }
            
            // Если нашли следующую секцию Host, выходим
            if trimmed.starts_with("Host ") {
                break;
            }
        }
    }
    
    if let Some(path_str) = identity_file {
        // Разворачиваем ~ в полный путь
        let expanded_path = if path_str.starts_with('~') {
            path_str.replacen("~", &home_dir, 1)
        } else if !PathBuf::from(&path_str).is_absolute() {
            // Относительный путь относительно ~/.ssh
            PathBuf::from(&home_dir).join(".ssh").join(&path_str).to_string_lossy().to_string()
        } else {
            path_str
        };
        
        let key_path = PathBuf::from(&expanded_path);
        if key_path.exists() {
            return Ok(Some(key_path));
        }
    }
    
    Ok(None)
}

/// Получение SSH конфигурации из SSH config для указанного хоста
pub fn get_ssh_config_for_host(hostname: &str) -> Result<Option<(String, u16, String, PathBuf)>> {
    let home_dir = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .context("Failed to get home directory")?;
    
    let config_path = PathBuf::from(&home_dir).join(".ssh").join("config");
    
    if !config_path.exists() {
        return Ok(None);
    }
    
    let file = fs::File::open(&config_path)
        .context("Failed to open SSH config")?;
    let reader = BufReader::new(file);
    
    let mut in_host_section = false;
    let mut hostname_val: Option<String> = None;
    let mut port: Option<u16> = Some(22); // По умолчанию 22
    let mut user: Option<String> = None;
    let mut identity_file: Option<String> = None;
    
    for line in reader.lines() {
        let line = line.context("Failed to read SSH config line")?;
        let trimmed = line.trim();
        
        // Пропускаем комментарии и пустые строки
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        
        // Проверяем начало секции Host
        if trimmed.starts_with("Host ") {
            let hosts: Vec<&str> = trimmed[5..].split_whitespace().collect();
            in_host_section = hosts.iter().any(|h| *h == hostname || *h == "*");
            if in_host_section {
                // Сбрасываем для новой секции
                hostname_val = None;
                port = Some(22);
                user = None;
                identity_file = None;
            }
            continue;
        }
        
        // Если мы в нужной секции Host, собираем параметры
        if in_host_section {
            if trimmed.starts_with("HostName ") {
                hostname_val = Some(trimmed[9..].trim().to_string());
            } else if trimmed.starts_with("Port ") {
                if let Ok(p) = trimmed[5..].trim().parse::<u16>() {
                    port = Some(p);
                }
            } else if trimmed.starts_with("User ") {
                user = Some(trimmed[5..].trim().to_string());
            } else if trimmed.starts_with("IdentityFile ") {
                let path = trimmed[13..].trim();
                let path = path.trim_matches('"').trim_matches('\'');
                identity_file = Some(path.to_string());
            }
        }
    }
    
    // Проверяем, что нашли все необходимые параметры
    if let (Some(host), Some(port_val), Some(username), Some(key_path_str)) = 
        (hostname_val, port, user, identity_file) {
        
        // Разворачиваем ~ в полный путь
        let expanded_path = if key_path_str.starts_with('~') {
            key_path_str.replacen("~", &home_dir, 1)
        } else if !PathBuf::from(&key_path_str).is_absolute() {
            PathBuf::from(&home_dir).join(".ssh").join(&key_path_str).to_string_lossy().to_string()
        } else {
            key_path_str
        };
        
        let key_path = PathBuf::from(&expanded_path);
        if key_path.exists() {
            return Ok(Some((host, port_val, username, key_path)));
        }
    }
    
    Ok(None)
}

/// Загрузка существующего SSH ключа из файла
pub fn load_existing_key(key_path: &Path) -> Result<SshKeyPair> {
    println!("Загрузка существующего ключа из: {}", key_path.display());
    
    // Читаем приватный ключ
    let private_key_content = fs::read_to_string(key_path)
        .context("Failed to read private key file")?;
    
    // Парсим приватный ключ
    let private_key = PrivateKey::from_openssh(&private_key_content)
        .context("Failed to parse private key")?;
    
    // Получаем публичный ключ
    let public_key = private_key.public_key();
    
    // Конвертируем в OpenSSH формат
    let private_key_openssh = private_key.to_openssh(ssh_key::LineEnding::LF)
        .context("Failed to convert private key to OpenSSH format")?;
    
    let public_key_openssh = public_key.to_openssh()
        .context("Failed to convert public key to OpenSSH format")?;
    
    // Определяем тип ключа
    let key_type = match private_key.algorithm() {
        ssh_key::Algorithm::Ed25519 => "ed25519",
        ssh_key::Algorithm::Rsa { .. } => "rsa",
        _ => "unknown",
    };
    
    Ok(SshKeyPair {
        private_key: private_key_openssh.to_string(),
        public_key: public_key_openssh.to_string(),
        key_type: key_type.to_string(),
    })
}

/// Сохранение ключей локально в ~/.ssh/ и добавление в SSH config
pub fn save_keys_locally_and_add_to_config(
    key_pair: &SshKeyPair,
    hostname: &str,
    host: &str,
    port: u16,
    username: &str,
) -> Result<()> {
    // Получаем домашнюю директорию
    let home_dir = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .context("Failed to get home directory")?;
    
    let ssh_dir = PathBuf::from(&home_dir).join(".ssh");
    
    // Создаем директорию .ssh если её нет
    if !ssh_dir.exists() {
        fs::create_dir_all(&ssh_dir)
            .context("Failed to create .ssh directory")?;
        
        // Устанавливаем правильные права (700)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&ssh_dir)?.permissions();
            perms.set_mode(0o700);
            fs::set_permissions(&ssh_dir, perms)?;
        }
    }
    
    // Имена файлов ключей (используем универсальное имя, так как может быть Ed25519 или RSA)
    let key_name = format!("id_{}", hostname);
    let private_key_path = ssh_dir.join(&key_name);
    let public_key_path = ssh_dir.join(format!("{}.pub", key_name));
    
    // Сохраняем ключи
    save_key_pair(key_pair, &private_key_path, &public_key_path)?;
    
    // Добавляем запись в SSH config
    let config_path = ssh_dir.join("config");
    let config_entry = format!(
        "\n# Auto-generated entry for {}\nHost {}\n    HostName {}\n    Port {}\n    User {}\n    IdentityFile {}\n    IdentitiesOnly yes\n",
        hostname,
        hostname,
        host,
        port,
        username,
        private_key_path.display()
    );
    
    // Добавляем запись в конец файла (или создаем файл если его нет)
    if config_path.exists() {
        let mut existing_content = fs::read_to_string(&config_path)
            .context("Failed to read SSH config")?;
        
        // Проверяем, нет ли уже такой записи
        if !existing_content.contains(&format!("Host {}", hostname)) {
            existing_content.push_str(&config_entry);
            fs::write(&config_path, existing_content)
                .context("Failed to write SSH config")?;
        }
    } else {
        fs::write(&config_path, config_entry)
            .context("Failed to create SSH config")?;
        
        // Устанавливаем правильные права (600)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&config_path)?.permissions();
            perms.set_mode(0o600);
            fs::set_permissions(&config_path, perms)?;
        }
    }
    
    Ok(())
}

#[tauri::command]
pub async fn generate_ssh_key(
    use_ed25519: Option<bool>,
    hostname: Option<String>,
) -> Result<SshKeyPair, String> {
    // Если указано имя хоста, проверяем существующий ключ
    if let Some(ref host) = hostname {
        println!("Проверка существующего ключа для хоста: {}", host);
        if let Ok(Some(existing_key_path)) = find_existing_key_for_host(host) {
            println!("Найден существующий ключ: {}", existing_key_path.display());
            match load_existing_key(&existing_key_path) {
                Ok(key_pair) => {
                    println!("Существующий ключ загружен. Тип: {}, Публичный ключ: {}...", 
                        key_pair.key_type,
                        &key_pair.public_key.chars().take(50).collect::<String>());
                    return Ok(key_pair);
                }
                Err(e) => {
                    eprintln!("Не удалось загрузить существующий ключ: {}", e);
                    println!("Будет сгенерирован новый ключ...");
                }
            }
        } else {
            println!("Существующий ключ для хоста '{}' не найден, будет сгенерирован новый", host);
        }
    }
    
    // По умолчанию используем Ed25519 (быстрее и безопаснее)
    let use_ed25519 = use_ed25519.unwrap_or(true);
    
    println!("Генерация SSH ключа (без пароля)...");
    println!("Используемый алгоритм: {}", if use_ed25519 { "Ed25519" } else { "RSA 4096" });
    
    let result = if use_ed25519 {
        generate_ed25519_key()
    } else {
        generate_rsa_key()
    };
    
    match &result {
        Ok(key_pair) => {
            println!("SSH ключ успешно сгенерирован. Тип: {}, Публичный ключ: {}...", 
                key_pair.key_type,
                &key_pair.public_key.chars().take(50).collect::<String>());
        }
        Err(e) => {
            eprintln!("Ошибка генерации SSH ключа: {}", e);
            eprintln!("Детальная информация об ошибке: {:#}", e);
            // Выводим цепочку причин ошибки
            let mut cause = e.source();
            let mut cause_num = 1;
            while let Some(c) = cause {
                eprintln!("Причина #{}: {}", cause_num, c);
                cause = c.source();
                cause_num += 1;
            }
        }
    }
    result.map_err(|e| {
        let mut error_msg = format!("Failed to generate SSH key: {}", e);
        // Добавляем информацию о причинах
        if let Some(source) = e.source() {
            error_msg.push_str(&format!("\nПричина: {}", source));
        }
        error_msg
    })
}

#[tauri::command]
pub async fn get_ssh_config_from_hostname(hostname: String) -> Result<Option<(String, u16, String, String)>, String> {
    println!("Получение SSH конфигурации для хоста: {}", hostname);
    
    match get_ssh_config_for_host(&hostname) {
        Ok(Some((host, port, username, key_path))) => {
            // Загружаем ключ
            match load_existing_key(&key_path) {
                Ok(key_pair) => {
                    Ok(Some((host, port, username, key_pair.private_key)))
                }
                Err(e) => {
                    Err(format!("Failed to load key: {}", e))
                }
            }
        }
        Ok(None) => Ok(None),
        Err(e) => Err(format!("Failed to get SSH config: {}", e))
    }
}

#[tauri::command]
pub async fn save_ssh_keys_locally(
    key_pair: SshKeyPair,
    hostname: String,
    host: String,
    port: u16,
    username: String,
) -> Result<String, String> {
    println!("Сохранение SSH ключей локально для хоста: {}", hostname);
    
    // Проверяем, существует ли уже ключ для этого хоста
    if let Ok(Some(existing_key_path)) = find_existing_key_for_host(&hostname) {
        println!("Ключ для хоста '{}' уже существует: {}", hostname, existing_key_path.display());
        // Проверяем, есть ли запись в config
        let home_dir = env::var("HOME")
            .or_else(|_| env::var("USERPROFILE"))
            .map_err(|e| format!("Failed to get home directory: {}", e))?;
        let config_path = PathBuf::from(&home_dir).join(".ssh").join("config");
        
        if config_path.exists() {
            let content = fs::read_to_string(&config_path)
                .map_err(|e| format!("Failed to read SSH config: {}", e))?;
            if content.contains(&format!("Host {}", hostname)) {
                return Ok(format!("SSH ключ для хоста '{}' уже настроен. Можно подключиться через: ssh {}", hostname, hostname));
            }
        }
        
        // Если ключ есть, но нет записи в config - добавляем только запись
        save_keys_locally_and_add_to_config(&key_pair, &hostname, &host, port, &username)
            .map_err(|e| format!("Failed to add config entry: {}", e))?;
        
        return Ok(format!("Запись в SSH config добавлена для существующего ключа. Можно подключиться через: ssh {}", hostname));
    }
    
    // Ключа нет - сохраняем новый
    save_keys_locally_and_add_to_config(&key_pair, &hostname, &host, port, &username)
        .map_err(|e| format!("Failed to save keys locally: {}", e))?;
    
    Ok(format!("SSH ключи сохранены локально. Теперь можно подключиться через: ssh {}", hostname))
}

