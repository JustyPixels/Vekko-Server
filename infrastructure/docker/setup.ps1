<#
.SYNOPSIS
  Vekko Self-Hosted Server — Automated Interactive Setup Wizard (Windows PowerShell)
.DESCRIPTION
  Configures .env, docker-compose.generated.yml, Caddyfile.generated, and
  livekit/livekit.generated.yaml for 5 deployment modes:
    1) Standard Public VPS (Ports 80 & 443)
    2) Custom HTTPS Port + Let's Encrypt DNS-01 (ISP blocks 80/443)
    3) Cloudflare Tunnel (Zero inbound HTTP ports)
    4) Tailscale Private Server (*.ts.net HTTPS)
    5) Local Testing / Dev (http://127.0.0.1:8080 + Mailpit)
#>
param(
  [ValidateSet("", "1", "2", "3", "4", "5")]
  [string]$Mode = "",
  [string]$Domain = "",
  [int]$Port = 8443,
  [string]$ServerName = "My Vekko Community",
  [ValidateSet("cloudflare", "duckdns", "porkbun", "route53")]
  [string]$DnsProvider = "cloudflare",
  [string]$DnsToken = "",
  [string]$TunnelToken = "",
  [ValidateSet("", "mailpit", "custom")]
  [string]$SmtpMode = "",
  [string]$SmtpHost = "",
  [int]$SmtpPort = 587,
  [string]$SmtpEncryption = "starttls",
  [string]$SmtpUser = "",
  [string]$SmtpPass = "",
  [string]$SmtpFrom = "noreply@localhost",
  [bool]$EnableVoice = $true,
  [ValidateSet("vox_str0m", "livekit")][string]$SfuBackend = "vox_str0m",
  [string]$SfuPublicIp = "",
  [int]$MaxUploadMb = 25,
  [switch]$Experimental,
  [switch]$NoStart,
  [switch]$DryRun
)

$ErrorActionPreference = "Stop"
if ($DryRun) { $NoStart = $true }
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $ScriptDir

function Write-Utf8NoBom([string]$Path, [string]$Text) {
  $utf8 = New-Object System.Text.UTF8Encoding($false)
  [System.IO.File]::WriteAllText($Path, ($Text -replace "`r`n", "`n"), $utf8)
}

function New-RandomHex32 {
  $bytes = New-Object byte[] 32
  [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
  return -join ($bytes | ForEach-Object { $_.ToString("x2") })
}

function New-RandomBase6432 {
  $bytes = New-Object byte[] 32
  [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
  return [Convert]::ToBase64String($bytes)
}

function Read-Prompt([string]$Label, [string]$Default = "") {
  if ($Default) {
    $v = Read-Host "$Label [$Default]"
    if ([string]::IsNullOrWhiteSpace($v)) { return $Default }
    return $v.Trim()
  }
  return (Read-Host $Label).Trim()
}

function Read-SecretPrompt([string]$Label) {
  $sec = Read-Host $Label -AsSecureString
  $bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)
  try { return [System.Runtime.InteropServices.Marshal]::PtrToStringAuto($bstr) }
  finally { [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr) }
}

if (-not $DryRun) {
  if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
    throw "Docker is not installed. Install Docker Desktop (Windows) or Docker Engine first."
  }
  docker compose version | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "Docker Compose v2 ('docker compose') is required." }
}

Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host "   Vekko Self-Hosted Server — Automated Setup Wizard" -ForegroundColor Cyan
Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host ""

$Interactive = -not $NoStart

if ([string]::IsNullOrWhiteSpace($Mode)) {
  Write-Host "Select your deployment mode:"
  Write-Host "  1) Standard Public VPS      (Ports 80 & 443 open, automatic Let's Encrypt HTTPS)"
  Write-Host "  2) Custom Port + DNS-01     (ISP blocks 80/443 — e.g. port 8443 + Cloudflare DNS)"
  Write-Host "  3) Cloudflare Tunnel        (Zero inbound HTTP ports / behind CGNAT)"
  Write-Host "  4) Tailscale Private Server (*.ts.net HTTPS, zero router port forwarding)"
  Write-Host "  5) Local Testing / Dev      (http://127.0.0.1:8080 + Mailpit inbox, no domain needed)"
  Write-Host ""
  $Mode = Read-Prompt "Choose mode (1-5)" "1"
}

if ($Mode -notin @("1", "2", "3", "4", "5")) {
  throw "Invalid mode '$Mode'. Choose 1..5."
}

if ($Interactive -and $ServerName -eq "My Vekko Community") {
  $ServerName = Read-Prompt "Server display name" $ServerName
}

if ($Mode -ne "5" -and [string]::IsNullOrWhiteSpace($Domain)) {
  if ($Mode -eq "4") {
    $Domain = Read-Prompt "Tailscale MagicDNS hostname (e.g. vekko-box.tail1234.ts.net)" "vekko.tailnet.ts.net"
  } else {
    $Domain = Read-Prompt "Public domain name (e.g. vekko.example.com)" "vekko.example.com"
  }
}

$CaddyImage = "caddy:2-alpine"
$DnsEnvKey = ""
if ($Mode -eq "2") {
  if ($Interactive) {
    $Port = [int](Read-Prompt "Custom HTTPS port to expose" "$Port")
    Write-Host "DNS provider for Let's Encrypt DNS-01:"
    Write-Host "  1) cloudflare   2) duckdns   3) porkbun   4) route53"
    $dnsChoice = Read-Prompt "Choose DNS provider (1-4)" "1"
    $DnsProvider = switch ($dnsChoice) {
      "2" { "duckdns" }
      "3" { "porkbun" }
      "4" { "route53" }
      default { "cloudflare" }
    }
    if ([string]::IsNullOrWhiteSpace($DnsToken)) {
      $DnsToken = Read-SecretPrompt "Enter $DnsProvider API token"
    }
  }
  switch ($DnsProvider) {
    "duckdns" { $CaddyImage = "ghcr.io/caddybuilds/caddy-duckdns:alpine"; $DnsEnvKey = "DUCKDNS_API_TOKEN" }
    "porkbun" { $CaddyImage = "ghcr.io/caddybuilds/caddy-porkbun:alpine"; $DnsEnvKey = "PORKBUN_API_KEY" }
    "route53" { $CaddyImage = "ghcr.io/caddybuilds/caddy-route53:alpine"; $DnsEnvKey = "AWS_ACCESS_KEY_ID" }
    default   { $CaddyImage = "ghcr.io/caddybuilds/caddy-cloudflare:alpine"; $DnsEnvKey = "CF_API_TOKEN" }
  }
}

if ($Mode -eq "3" -and [string]::IsNullOrWhiteSpace($TunnelToken)) {
  if ($Interactive) {
    $TunnelToken = Read-SecretPrompt "Enter Cloudflare Tunnel token (from Zero Trust dashboard)"
  } else {
    $TunnelToken = "REPLACE_WITH_CLOUDFLARE_TUNNEL_TOKEN"
  }
}

if ($Mode -eq "5") {
  $SmtpMode = "mailpit"
} elseif ([string]::IsNullOrWhiteSpace($SmtpMode)) {
  if ($Interactive) {
    Write-Host ""
    Write-Host "Email verification (6-digit signup codes):"
    Write-Host "  1) Built-in Mailpit (testing inbox at http://127.0.0.1:8025 — no real SMTP needed)"
    Write-Host "  2) Real SMTP Relay  (Gmail/Resend/Postmark/Fastmail/self-hosted)"
    $smtpChoice = Read-Prompt "Choose SMTP option (1-2)" "2"
    $SmtpMode = if ($smtpChoice -eq "1") { "mailpit" } else { "custom" }
  } else {
    $SmtpMode = "mailpit"
  }
}

if ($SmtpMode -eq "mailpit") {
  $SmtpHost = "mailpit"
  $SmtpPort = 1025
  $SmtpEncryption = "none"
  $SmtpFrom = "noreply@localhost"
} elseif ($Interactive -and [string]::IsNullOrWhiteSpace($SmtpHost)) {
  $SmtpHost = Read-Prompt "SMTP host (e.g. smtp.resend.com)" "smtp.example.com"
  $SmtpPort = [int](Read-Prompt "SMTP port" "587")
  $SmtpEncryption = Read-Prompt "SMTP encryption (starttls | tls | none)" "starttls"
  $SmtpUser = Read-Prompt "SMTP username" ""
  $SmtpPass = Read-SecretPrompt "SMTP password / API key"
  $defaultFrom = if ($Domain) { "noreply@$Domain" } else { "noreply@example.com" }
  $SmtpFrom = Read-Prompt "From email address" $defaultFrom
}

if ($Interactive) {
  Write-Host ""
  $vAns = Read-Prompt "Enable SFU + Coturn voice/video stack? (yes/no)" "yes"
  $EnableVoice = -not ($vAns -match "^[Nn]")
  if ($EnableVoice) {
    Write-Host "SFU Backend: 1) vox_str0m (embedded Rust SFU, recommended)  2) livekit (external container)"
    $sfuAns = Read-Prompt "Select SFU backend (1 or 2)" "1"
    if ($sfuAns -eq "2" -or $sfuAns -eq "livekit") { $SfuBackend = "livekit" } else { $SfuBackend = "vox_str0m" }
    if ($SfuBackend -eq "vox_str0m" -and $Mode -ne "5") {
      $SfuPublicIp = Read-Prompt "Public IPv4 for vox_str0m ICE host candidate (blank = auto-detect)" ""
    }
  }
  $MaxUploadMb = [int](Read-Prompt "Max attachment upload size (MiB)" "$MaxUploadMb")
}

$MaxUploadBytes = [long]$MaxUploadMb * 1024 * 1024
$PostgresPassword = New-RandomHex32
$JwtSeed = New-RandomBase6432
$CodePepper = New-RandomHex32
$TurnSecret = New-RandomHex32
$LiveKitKey = "vox_" + (New-RandomHex32).Substring(0, 12)
$LiveKitSecret = New-RandomHex32

if ($Experimental) {
  $ProjectName = "vox-exp"
  $ContainerPrefix = "vox-exp"
  $NetName = "vox_exp_internal"
  $DbName = "vox_exp"
  $VolPg = "vox_exp_pgdata"
  $VolAtt = "vox_exp_attachments"
  $VolCaddyData = "caddy_exp_data"
  $VolCaddyCfg = "caddy_exp_config"
  $LocalHttpPort = 8081
  $MailpitUiPort = 8026
  if (-not $PSBoundParameters.ContainsKey("Port") -and $Port -eq 8443) { $Port = 8444 }
  if ($Mode -eq "1") {
    Write-Host "! Mode 1 binds host ports 80/443, which collides with a running production Vekko server." -ForegroundColor Yellow
  }
} else {
  $ProjectName = "vox"
  $ContainerPrefix = "vox"
  $NetName = "vox_internal"
  $DbName = "vox"
  $VolPg = "vox_pgdata"
  $VolAtt = "vox_attachments"
  $VolCaddyData = "caddy_data"
  $VolCaddyCfg = "caddy_config"
  $LocalHttpPort = 8080
  $MailpitUiPort = 8025
}

switch ($Mode) {
  "1" { $PublicUrl = "https://$Domain"; $LiveKitUrl = "wss://$Domain/livekit"; $TurnHost = $Domain }
  "2" { $PublicUrl = "https://${Domain}:${Port}"; $LiveKitUrl = "wss://${Domain}:${Port}/livekit"; $TurnHost = $Domain }
  "3" { $PublicUrl = "https://$Domain"; $LiveKitUrl = "wss://$Domain/livekit"; $TurnHost = $Domain }
  "4" { $PublicUrl = "https://$Domain"; $LiveKitUrl = "wss://$Domain/livekit"; $TurnHost = $Domain }
  "5" { $Domain = "127.0.0.1"; $PublicUrl = "http://127.0.0.1:${LocalHttpPort}"; $LiveKitUrl = "ws://127.0.0.1:7880"; $TurnHost = "127.0.0.1" }
}

if ($EnableVoice) {
  if ($Experimental) {
    $StunUrls = "stun:stun.l.google.com:19302"
    $TurnUrls = ""
  } else {
    $StunUrls = "stun:${TurnHost}:3478"
    $TurnUrls = "turn:${TurnHost}:3478?transport=udp,turn:${TurnHost}:3478?transport=tcp"
  }
} else {
  $StunUrls = ""
  $TurnUrls = ""
  $LiveKitUrl = ""
}

if (Test-Path ".env") {
  $ts = Get-Date -Format "yyyyMMdd_HHmmss"
  Copy-Item ".env" ".env.backup.$ts"
  Write-Host "! Backed up existing .env to .env.backup.$ts" -ForegroundColor Yellow
}

New-Item -ItemType Directory -Force -Path "livekit" | Out-Null
$useExtIp = if ($Mode -in @("4", "5")) { "false" } else { "true" }
$livekitYaml = @"
# Generated by setup.ps1 — synced with .env LiveKit credentials
port: 7880
rtc:
  tcp_port: 7881
  udp_port: 7882
  use_external_ip: $useExtIp
turn:
  enabled: false
keys:
  ${LiveKitKey}: ${LiveKitSecret}
logging:
  level: info
"@
Write-Utf8NoBom (Join-Path $ScriptDir "livekit\livekit.generated.yaml") $livekitYaml

if ($Mode -eq "1") {
  Write-Utf8NoBom (Join-Path $ScriptDir "Caddyfile.generated") @'
{$VOX_DOMAIN} {
    encode zstd gzip

    header {
        X-Content-Type-Options "nosniff"
        X-Frame-Options "DENY"
        Referrer-Policy "no-referrer"
    }

    handle_path /livekit* {
        reverse_proxy livekit:7880 {
            header_up X-Real-IP {remote_host}
        }
    }

    reverse_proxy vox-server:8080 {
        header_up X-Real-IP {remote_host}
    }
}
'@
} elseif ($Mode -eq "2") {
  Write-Utf8NoBom (Join-Path $ScriptDir "Caddyfile.generated") @"
{`$VOX_DOMAIN}:${Port} {
    tls {
        dns ${DnsProvider} {env.${DnsEnvKey}}
    }
    encode zstd gzip

    header {
        X-Content-Type-Options "nosniff"
        X-Frame-Options "DENY"
        Referrer-Policy "no-referrer"
    }

    handle_path /livekit* {
        reverse_proxy livekit:7880 {
            header_up X-Real-IP {remote_host}
        }
    }

    reverse_proxy vox-server:8080 {
        header_up X-Real-IP {remote_host}
    }
}
"@
} elseif ($Mode -eq "3") {
  Write-Utf8NoBom (Join-Path $ScriptDir "Caddyfile.generated") @'
:8088 {
    encode zstd gzip

    header {
        X-Content-Type-Options "nosniff"
        X-Frame-Options "DENY"
        Referrer-Policy "no-referrer"
    }

    handle_path /livekit* {
        reverse_proxy livekit:7880
    }

    reverse_proxy vox-server:8080
}
'@
}

$envLines = @(
  "# Generated by Vekko setup.ps1 (Mode $Mode)",
  "COMPOSE_FILE=docker-compose.generated.yml",
  "COMPOSE_PROJECT_NAME=$ProjectName",
  "",
  "VOX_DOMAIN=$Domain",
  "VOX_PUBLIC_URL=$PublicUrl",
  "VOX_SERVER_NAME=$ServerName",
  "",
  "POSTGRES_DB=$DbName",
  "POSTGRES_USER=vox",
  "POSTGRES_PASSWORD=$PostgresPassword",
  "",
  "VOX_AUTO_MIGRATE=true",
  "VOX_LOG=vekko_server=info,tower_http=info,sqlx::query=warn",
  "VOX_LOG_FORMAT=json",
  "",
  "VOX_JWT_ED25519_SEED=$JwtSeed",
  "VOX_CODE_PEPPER=$CodePepper",
  "VOX_REGISTRATION_ENABLED=true",
  "",
  "VOX_MAX_UPLOAD_BYTES=$MaxUploadBytes",
  "VOX_ALLOW_EXECUTABLES=false",
  "",
  "VOX_P2P_ALLOWED=true",
  "VOX_STUN_URLS=$StunUrls",
  "VOX_TURN_URLS=$TurnUrls",
  "VOX_TURN_STATIC_SECRET=$TurnSecret",
  "",
  "VOX_SFU_BACKEND=$SfuBackend",
  "VOX_SFU_UDP_PORT=7884",
  "VOX_SFU_PUBLIC_IP=$SfuPublicIp",
  "",
  "VOX_LIVEKIT_URL=$LiveKitUrl",
  "VOX_LIVEKIT_API_KEY=$LiveKitKey",
  "VOX_LIVEKIT_API_SECRET=$LiveKitSecret",
  "",
  "VOX_SMTP_HOST=$SmtpHost",
  "VOX_SMTP_PORT=$SmtpPort",
  "VOX_SMTP_ENCRYPTION=$SmtpEncryption",
  "VOX_SMTP_USERNAME=$SmtpUser",
  "VOX_SMTP_PASSWORD=$SmtpPass",
  "VOX_SMTP_FROM_ADDRESS=$SmtpFrom",
  "VOX_SMTP_FROM_NAME=$ServerName"
)
if ($Mode -eq "2" -and $DnsEnvKey) { $envLines += "$DnsEnvKey=$DnsToken" }
if ($Mode -eq "3") { $envLines += "CLOUDFLARE_TUNNEL_TOKEN=$TunnelToken" }
Write-Utf8NoBom (Join-Path $ScriptDir ".env") ($envLines -join "`n")

$compose = @"
# Generated by Vekko setup.ps1
services:
  postgres:
    image: postgres:17-alpine
    container_name: ${ContainerPrefix}-postgres
    restart: unless-stopped
    environment:
      POSTGRES_DB: `${POSTGRES_DB:-$DbName}
      POSTGRES_USER: `${POSTGRES_USER:-vox}
      POSTGRES_PASSWORD: `${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}
    volumes:
      - ${VolPg}:/var/lib/postgresql/data
    networks:
      - $NetName
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U `${POSTGRES_USER:-vox} -d `${POSTGRES_DB:-$DbName}"]
      interval: 10s
      timeout: 5s
      retries: 5

  vox-server:
    build:
      context: ../..
      dockerfile: infrastructure/docker/Dockerfile.server
    container_name: ${ContainerPrefix}-server
    restart: unless-stopped
    depends_on:
      postgres:
        condition: service_healthy
    environment:
      VOX_BIND_ADDR: 0.0.0.0:8080
      VOX_SERVER_NAME: `${VOX_SERVER_NAME:-My Vekko Community}
      VOX_PUBLIC_URL: `${VOX_PUBLIC_URL}
      DATABASE_URL: postgres://`${POSTGRES_USER:-vox}:`${POSTGRES_PASSWORD}@postgres:5432/`${POSTGRES_DB:-$DbName}
      VOX_AUTO_MIGRATE: `${VOX_AUTO_MIGRATE:-true}
      VOX_LOG: `${VOX_LOG:-vekko_server=info,tower_http=info,sqlx::query=warn}
      VOX_LOG_FORMAT: `${VOX_LOG_FORMAT:-json}
      VOX_JWT_ED25519_SEED: `${VOX_JWT_ED25519_SEED}
      VOX_CODE_PEPPER: `${VOX_CODE_PEPPER}
      VOX_REGISTRATION_ENABLED: `${VOX_REGISTRATION_ENABLED:-true}
      VOX_ATTACHMENTS_DIR: /data/attachments
      VOX_MAX_UPLOAD_BYTES: `${VOX_MAX_UPLOAD_BYTES:-26214400}
      VOX_ALLOW_EXECUTABLES: `${VOX_ALLOW_EXECUTABLES:-false}
      VOX_P2P_ALLOWED: `${VOX_P2P_ALLOWED:-true}
      VOX_STUN_URLS: `${VOX_STUN_URLS:-}
      VOX_TURN_URLS: `${VOX_TURN_URLS:-}
      VOX_TURN_STATIC_SECRET: `${VOX_TURN_STATIC_SECRET:-}
      VOX_SFU_BACKEND: `${VOX_SFU_BACKEND:-vox_str0m}
      VOX_SFU_UDP_PORT: `${VOX_SFU_UDP_PORT:-7884}
      VOX_SFU_PUBLIC_IP: `${VOX_SFU_PUBLIC_IP:-}
      VOX_LIVEKIT_URL: `${VOX_LIVEKIT_URL:-}
      VOX_LIVEKIT_API_KEY: `${VOX_LIVEKIT_API_KEY:-}
      VOX_LIVEKIT_API_SECRET: `${VOX_LIVEKIT_API_SECRET:-}
      VOX_SMTP_HOST: `${VOX_SMTP_HOST:-}
      VOX_SMTP_PORT: `${VOX_SMTP_PORT:-587}
      VOX_SMTP_ENCRYPTION: `${VOX_SMTP_ENCRYPTION:-starttls}
      VOX_SMTP_USERNAME: `${VOX_SMTP_USERNAME:-}
      VOX_SMTP_PASSWORD: `${VOX_SMTP_PASSWORD:-}
      VOX_SMTP_FROM_ADDRESS: `${VOX_SMTP_FROM_ADDRESS:-noreply@localhost}
      VOX_SMTP_FROM_NAME: `${VOX_SMTP_FROM_NAME:-Vekko Server}
    volumes:
      - ${VolAtt}:/data/attachments
"@

if ($Mode -in @("4", "5") -or ($EnableVoice -and $SfuBackend -eq "vox_str0m")) {
  $compose += @"

    ports:
"@
  if ($Mode -in @("4", "5")) {
    $compose += @"

      - "127.0.0.1:${LocalHttpPort}:8080"
"@
  }
  if ($EnableVoice -and $SfuBackend -eq "vox_str0m") {
    $compose += @"

      - "7884:7884/udp"
"@
  }
}

$compose += @"

    networks:
      - $NetName
"@

if ($SmtpMode -eq "mailpit") {
  $compose += @"

  mailpit:
    image: axllent/mailpit:latest
    container_name: ${ContainerPrefix}-mailpit
    restart: unless-stopped
    ports:
      - "127.0.0.1:${MailpitUiPort}:8025"
    networks:
      - $NetName
"@
}

if ($EnableVoice) {
  if ($SfuBackend -eq "livekit") {
    $compose += @"

  livekit:
    image: livekit/livekit-server:v1.8
    container_name: ${ContainerPrefix}-livekit
    restart: unless-stopped
    ports:
      - "7881:7881/tcp"
      - "7882:7882/udp"
"@
    if ($Mode -in @("4", "5")) {
      $compose += @"

      - "127.0.0.1:7880:7880"
"@
    }
    $compose += @"

    volumes:
      - ./livekit/livekit.generated.yaml:/etc/livekit.yaml:ro
    command: ["--config", "/etc/livekit.yaml"]
    networks:
      - $NetName
"@
  }

  if (-not $Experimental) {
    $compose += @"

  coturn:
    image: coturn/coturn:4.6-alpine
    container_name: ${ContainerPrefix}-coturn
    restart: unless-stopped
    ports:
      - "3478:3478/tcp"
      - "3478:3478/udp"
    volumes:
      - ./coturn/turnserver.conf:/etc/coturn/turnserver.conf:ro
    command:
      - "-c"
      - "/etc/coturn/turnserver.conf"
      - "--static-auth-secret=`${VOX_TURN_STATIC_SECRET}"
    networks:
      - $NetName
"@
  }
}

if ($Mode -eq "1") {
  $compose += @"

  caddy:
    image: caddy:2-alpine
    container_name: ${ContainerPrefix}-caddy
    restart: unless-stopped
    depends_on:
      - vox-server
    ports:
      - "80:80"
      - "443:443"
    environment:
      VOX_DOMAIN: `${VOX_DOMAIN}
    volumes:
      - ./Caddyfile.generated:/etc/caddy/Caddyfile:ro
      - ${VolCaddyData}:/data
      - ${VolCaddyCfg}:/config
    networks:
      - $NetName
"@
} elseif ($Mode -eq "2") {
  $compose += @"

  caddy:
    image: $CaddyImage
    container_name: ${ContainerPrefix}-caddy
    restart: unless-stopped
    depends_on:
      - vox-server
    ports:
      - "${Port}:${Port}"
    environment:
      VOX_DOMAIN: `${VOX_DOMAIN}
      ${DnsEnvKey}: `${${DnsEnvKey}}
    volumes:
      - ./Caddyfile.generated:/etc/caddy/Caddyfile:ro
      - ${VolCaddyData}:/data
      - ${VolCaddyCfg}:/config
    networks:
      - $NetName
"@
} elseif ($Mode -eq "3") {
  $compose += @"

  caddy:
    image: caddy:2-alpine
    container_name: ${ContainerPrefix}-caddy
    restart: unless-stopped
    depends_on:
      - vox-server
    volumes:
      - ./Caddyfile.generated:/etc/caddy/Caddyfile:ro
    networks:
      - $NetName

  cloudflared:
    image: cloudflare/cloudflared:latest
    container_name: ${ContainerPrefix}-cloudflared
    restart: unless-stopped
    depends_on:
      - caddy
    command: tunnel --no-autoupdate run
    environment:
      TUNNEL_TOKEN: `${CLOUDFLARE_TUNNEL_TOKEN}
    networks:
      - $NetName
"@
}

$compose += @"

networks:
  ${NetName}:
    driver: bridge

volumes:
  ${VolPg}:
  ${VolAtt}:
  ${VolCaddyData}:
  ${VolCaddyCfg}:
"@
Write-Utf8NoBom (Join-Path $ScriptDir "docker-compose.generated.yml") $compose

Write-Host "✓ Generated .env, docker-compose.generated.yml, and configs." -ForegroundColor Green
Write-Host ""
Write-Host "==================== Setup Summary ====================" -ForegroundColor Cyan
Write-Host "  Mode:           $Mode"
Write-Host "  SFU Backend:    $SfuBackend"
if ($Experimental) { Write-Host "  Isolation:      experimental (vox-exp-*)" }
Write-Host "  Desktop URL:    $PublicUrl"
if ($SmtpMode -eq "mailpit") {
  Write-Host "  Mailpit Inbox:  http://127.0.0.1:$MailpitUiPort  (6-digit signup codes)"
}
switch ($Mode) {
  "1" { Write-Host "  Firewall Ports: 80/tcp, 443/tcp, 7884/udp (vox_str0m) or 7881/tcp+7882/udp (livekit)" }
  "2" { Write-Host "  Firewall Ports: ${Port}/tcp, 7884/udp (vox_str0m) or 7881/tcp+7882/udp (livekit)" }
  "3" { Write-Host "  Cloudflare UI:  Point '$Domain' -> HTTP service 'http://caddy:8088'" }
  "4" { Write-Host "  Tailscale Cmds: tailscale serve --bg --https=443 http://127.0.0.1:$LocalHttpPort" }
  "5" { Write-Host "  Local Access:   http://127.0.0.1:$LocalHttpPort (no router ports required)" }
}
Write-Host "=======================================================" -ForegroundColor Cyan

if ($NoStart) {
  Write-Host "✓ Dry-run/no-start complete. Start later with: docker compose up -d --build" -ForegroundColor Green
  exit 0
}

$startAns = Read-Prompt "Start Vekko Server stack now? (Y/n)" "Y"
if ($startAns -match "^[Yy]") {
  docker compose up -d --build
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  if ($Mode -eq "4" -and (Get-Command tailscale -ErrorAction SilentlyContinue)) {
    tailscale serve --bg --https=443 "http://127.0.0.1:$LocalHttpPort"
    if ($EnableVoice -and $SfuBackend -eq "livekit") {
      tailscale serve --bg --https=443 --set-path /livekit http://127.0.0.1:7880
    }
  }
  Write-Host "✓ Vekko Server started! Check status with: docker compose ps" -ForegroundColor Green
}
