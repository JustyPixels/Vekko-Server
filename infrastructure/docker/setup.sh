#!/usr/bin/env bash
set -euo pipefail

# Vekko Self-Hosted Server — Automated Interactive Setup Wizard (Linux / macOS)
# Supports 5 deployment modes:
#   1) Standard Public VPS (Ports 80 & 443, Automatic Let's Encrypt)
#   2) Custom HTTPS Port + Let's Encrypt DNS-01 (ISP blocks 80/443)
#   3) Cloudflare Tunnel (Zero inbound HTTP ports / CGNAT-friendly)
#   4) Tailscale Private Server (*.ts.net, zero router port forwarding)
#   5) Local Testing / Dev Mode (http://127.0.0.1:8080 + Mailpit inbox)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

MODE=""
DOMAIN=""
CUSTOM_PORT="8443"
SERVER_NAME="My Vekko Community"
DNS_PROVIDER="cloudflare"
DNS_TOKEN=""
CF_TUNNEL_TOKEN=""
SMTP_MODE=""
SMTP_HOST=""
SMTP_PORT="587"
SMTP_ENC="starttls"
SMTP_USER=""
SMTP_PASS=""
SMTP_FROM="noreply@localhost"
ENABLE_VOICE="true"
SFU_BACKEND="vox_str0m"
SFU_PUBLIC_IP=""
EXPERIMENTAL="false"
PORT_EXPLICIT="false"
MAX_UPLOAD_MB="25"
NO_START="false"
DRY_RUN="false"

usage() {
  cat <<'EOF'
Vekko Server Setup Wizard (Linux / macOS)

Usage:
  ./setup.sh [options]

Options:
  --mode <1-5>          1=Standard(80/443), 2=CustomPort+DNS01, 3=CloudflareTunnel, 4=Tailscale, 5=Local+Mailpit
  --domain <host>       Public or Tailscale domain (e.g. vekko.example.com)
  --port <port>         Custom HTTPS port for Mode 2 (default: 8443)
  --server-name <name>  Community/Server display name
  --dns-provider <name> cloudflare | duckdns | porkbun | route53 (Mode 2)
  --dns-token <token>   DNS API token (Mode 2)
  --tunnel-token <tok>  Cloudflare Tunnel token (Mode 3)
  --smtp-mode <mode>    mailpit | custom
  --voice <true|false>  Include SFU + Coturn voice/video stack (default: true)
  --sfu <backend>       vox_str0m (embedded, default) | livekit
  --experimental        Isolate containers/volumes/ports (vox-exp-*) for side-by-side testing
  --max-upload-mb <n>   Max attachment size in MiB (default: 25)
  --no-start            Generate files without running docker compose up
  --dry-run             Same as --no-start
  -h, --help            Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --mode) MODE="${2:-}"; shift 2 ;;
    --domain) DOMAIN="${2:-}"; shift 2 ;;
    --port) CUSTOM_PORT="${2:-8443}"; PORT_EXPLICIT="true"; shift 2 ;;
    --server-name) SERVER_NAME="${2:-}"; shift 2 ;;
    --dns-provider) DNS_PROVIDER="${2:-cloudflare}"; shift 2 ;;
    --dns-token) DNS_TOKEN="${2:-}"; shift 2 ;;
    --tunnel-token) CF_TUNNEL_TOKEN="${2:-}"; shift 2 ;;
    --smtp-mode) SMTP_MODE="${2:-}"; shift 2 ;;
    --voice) ENABLE_VOICE="${2:-true}"; shift 2 ;;
    --sfu) SFU_BACKEND="${2:-vox_str0m}"; shift 2 ;;
    --experimental) EXPERIMENTAL="true"; shift ;;
    --max-upload-mb) MAX_UPLOAD_MB="${2:-25}"; shift 2 ;;
    --no-start) NO_START="true"; shift ;;
    --dry-run) DRY_RUN="true"; NO_START="true"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
  esac
done

say() { printf '\033[1;36m%s\033[0m\n' "$*"; }
ok() { printf '\033[1;32m✓ %s\033[0m\n' "$*"; }
warn() { printf '\033[1;33m! %s\033[0m\n' "$*"; }
err() { printf '\033[1;31m✗ %s\033[0m\n' "$*" >&2; }

prompt() {
  local label="$1" default="${2:-}" val=""
  if [[ -n "$default" ]]; then
    read -r -p "$label [$default]: " val
    echo "${val:-$default}"
  else
    read -r -p "$label: " val
    echo "$val"
  fi
}

prompt_secret() {
  local label="$1" val=""
  read -r -s -p "$label: " val
  echo "" >&2
  echo "$val"
}

gen_hex32() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import secrets; print(secrets.token_hex(32))'
  else
    head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n'
  fi
}

gen_b64_32() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -base64 32 | tr -d '\n'
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import secrets, base64; print(base64.b64encode(secrets.token_bytes(32)).decode())'
  else
    head -c 32 /dev/urandom | base64 | tr -d '\n'
  fi
}

if [[ "$DRY_RUN" != "true" ]]; then
  if ! command -v docker >/dev/null 2>&1; then
    err "Docker is not installed. Install Docker Engine + Compose v2 first."
    exit 1
  fi
  if ! docker compose version >/dev/null 2>&1; then
    err "Docker Compose v2 ('docker compose') is required."
    exit 1
  fi
fi

prepare_workspace_permissions() {
  local issues=()
  local targets=(
    ".env"
    "docker-compose.generated.yml"
    "Caddyfile.generated"
    "livekit/livekit.generated.yaml"
  )
  local dir_traps=(
    "Caddyfile.generated"
    "livekit/livekit.generated.yaml"
  )

  # Remove stray directories created if Docker bind-mounted a missing file
  for d in "${dir_traps[@]}"; do
    if [[ -d "$d" ]]; then
      if [[ -w "." && -w "$(dirname "$d")" ]] && rm -rf "$d" 2>/dev/null; then
        warn "Removed stray directory '$d' (created by Docker bind-mount)."
      else
        issues+=("$d (is a directory and not removable by current user)")
      fi
    fi
  done

  if [[ ! -w "$SCRIPT_DIR" ]]; then
    issues+=("$SCRIPT_DIR (directory not writable)")
  fi

  if [[ -e "livekit" && ! -d "livekit" ]]; then
    issues+=("$SCRIPT_DIR/livekit (exists and is not a directory)")
  elif [[ -d "livekit" ]]; then
    if [[ ! -w "livekit" || ! -x "livekit" ]]; then
      issues+=("$SCRIPT_DIR/livekit (directory not writable/executable)")
    fi
  elif [[ -w "$SCRIPT_DIR" ]]; then
    if ! mkdir -p "livekit" 2>/dev/null; then
      issues+=("$SCRIPT_DIR/livekit (cannot create directory)")
    fi
  fi

  for t in "${targets[@]}"; do
    if [[ -d "$t" ]]; then
      issues+=("$SCRIPT_DIR/$t (is a directory)")
    elif [[ -e "$t" && ! -w "$t" ]]; then
      issues+=("$SCRIPT_DIR/$t (file not writable)")
    fi
  done

  if [[ ${#issues[@]} -eq 0 ]]; then
    return 0
  fi

  warn "Permission issue(s) detected in $SCRIPT_DIR:"
  for item in "${issues[@]}"; do
    echo "  - $item" >&2
  done

  local uid_now
  uid_now="${EUID:-$(id -u)}"
  if [[ "$uid_now" -ne 0 && -t 0 ]] && command -v sudo >/dev/null 2>&1; then
    local fix_ans
    fix_ans="$(prompt "Fix ownership/permissions in $SCRIPT_DIR with sudo now? (Y/n)" "Y")"
    if [[ "$fix_ans" =~ ^[Yy] ]]; then
      sudo chown -R "$(id -u):$(id -g)" "$SCRIPT_DIR"
      sudo chmod u+rwx "$SCRIPT_DIR"
      for d in "${dir_traps[@]}"; do
        [[ -d "$d" ]] && sudo rm -rf "$d"
      done
      mkdir -p "$SCRIPT_DIR/livekit"
      chmod u+rwx "$SCRIPT_DIR/livekit"
      for t in "${targets[@]}"; do
        [[ -e "$t" && ! -w "$t" ]] && chmod u+rw "$t"
      done
      ok "Workspace ownership and permissions repaired."
      return 0
    fi
  fi

  err "Cannot write generated configuration files in $SCRIPT_DIR."
  echo "Run these commands to fix ownership and clear any Docker-created directories, then re-run ./setup.sh:" >&2
  echo "  sudo chown -R \"\$(id -u):\$(id -g)\" \"$SCRIPT_DIR\"" >&2
  echo "  sudo rm -rf \"$SCRIPT_DIR/livekit/livekit.generated.yaml\" \"$SCRIPT_DIR/Caddyfile.generated\"" >&2
  echo "Or run directly with: sudo ./setup.sh" >&2
  exit 1
}

prepare_workspace_permissions

say "=========================================================="
say "   Vekko Self-Hosted Server — Automated Setup Wizard"
say "=========================================================="
echo ""

if [[ -z "$MODE" ]]; then
  echo "Select your deployment mode:"
  echo "  1) Standard Public VPS      (Ports 80 & 443 open, automatic Let's Encrypt HTTPS)"
  echo "  2) Custom Port + DNS-01     (ISP blocks 80/443 — e.g. port 8443 + Cloudflare DNS)"
  echo "  3) Cloudflare Tunnel        (Zero inbound HTTP ports / behind CGNAT)"
  echo "  4) Tailscale Private Server (*.ts.net HTTPS, zero router port forwarding)"
  echo "  5) Local Testing / Dev      (http://127.0.0.1:8080 + Mailpit inbox, no domain needed)"
  echo ""
  MODE="$(prompt "Choose mode (1-5)" "1")"
fi

if [[ ! "$MODE" =~ ^[1-5]$ ]]; then
  err "Invalid mode '$MODE'. Choose 1..5."
  exit 1
fi

if [[ "$SERVER_NAME" == "My Vekko Community" && -t 0 && "$NO_START" != "true" ]]; then
  SERVER_NAME="$(prompt "Server display name" "$SERVER_NAME")"
fi

if [[ "$MODE" != "5" && -z "$DOMAIN" ]]; then
  case "$MODE" in
    4) DOMAIN="$(prompt "Tailscale MagicDNS hostname (e.g. vekko-box.tail1234.ts.net)" "vekko.tailnet.ts.net")" ;;
    *) DOMAIN="$(prompt "Public domain name (e.g. vekko.example.com)" "vekko.example.com")" ;;
  esac
fi

CADDY_IMAGE="caddy:2-alpine"
DNS_ENV_KEY=""
if [[ "$MODE" == "2" ]]; then
  if [[ -t 0 && "$NO_START" != "true" ]]; then
    CUSTOM_PORT="$(prompt "Custom HTTPS port to expose" "$CUSTOM_PORT")"
    echo "DNS provider for Let's Encrypt DNS-01:"
    echo "  1) cloudflare   2) duckdns   3) porkbun   4) route53"
    local_dns_choice="$(prompt "Choose DNS provider (1-4)" "1")"
    case "$local_dns_choice" in
      2) DNS_PROVIDER="duckdns" ;;
      3) DNS_PROVIDER="porkbun" ;;
      4) DNS_PROVIDER="route53" ;;
      *) DNS_PROVIDER="cloudflare" ;;
    esac
    if [[ -z "$DNS_TOKEN" ]]; then
      DNS_TOKEN="$(prompt_secret "Enter $DNS_PROVIDER API token")"
    fi
  fi
  case "$DNS_PROVIDER" in
    cloudflare) CADDY_IMAGE="ghcr.io/caddybuilds/caddy-cloudflare:alpine"; DNS_ENV_KEY="CF_API_TOKEN" ;;
    duckdns)    CADDY_IMAGE="ghcr.io/caddybuilds/caddy-duckdns:alpine"; DNS_ENV_KEY="DUCKDNS_API_TOKEN" ;;
    porkbun)    CADDY_IMAGE="ghcr.io/caddybuilds/caddy-porkbun:alpine"; DNS_ENV_KEY="PORKBUN_API_KEY" ;;
    route53)    CADDY_IMAGE="ghcr.io/caddybuilds/caddy-route53:alpine"; DNS_ENV_KEY="AWS_ACCESS_KEY_ID" ;;
    *)          CADDY_IMAGE="ghcr.io/caddybuilds/caddy-cloudflare:alpine"; DNS_ENV_KEY="CF_API_TOKEN" ;;
  esac
fi

if [[ "$MODE" == "3" && -z "$CF_TUNNEL_TOKEN" ]]; then
  if [[ -t 0 && "$NO_START" != "true" ]]; then
    CF_TUNNEL_TOKEN="$(prompt_secret "Enter Cloudflare Tunnel token (from Zero Trust dashboard)")"
  else
    CF_TUNNEL_TOKEN="REPLACE_WITH_CLOUDFLARE_TUNNEL_TOKEN"
  fi
fi

# SMTP Configuration
if [[ "$MODE" == "5" ]]; then
  SMTP_MODE="mailpit"
elif [[ -z "$SMTP_MODE" ]]; then
  if [[ -t 0 && "$NO_START" != "true" ]]; then
    echo ""
    echo "Email verification (6-digit signup codes):"
    echo "  1) Built-in Mailpit (testing inbox at http://127.0.0.1:8025 — no real SMTP needed)"
    echo "  2) Real SMTP Relay  (Gmail/Resend/Postmark/Fastmail/self-hosted)"
    smtp_choice="$(prompt "Choose SMTP option (1-2)" "2")"
    [[ "$smtp_choice" == "1" ]] && SMTP_MODE="mailpit" || SMTP_MODE="custom"
  else
    SMTP_MODE="mailpit"
  fi
fi

if [[ "$SMTP_MODE" == "mailpit" ]]; then
  SMTP_HOST="mailpit"
  SMTP_PORT="1025"
  SMTP_ENC="none"
  SMTP_FROM="noreply@localhost"
else
  if [[ -z "$SMTP_HOST" && -t 0 ]]; then
    SMTP_HOST="$(prompt "SMTP host (e.g. smtp.resend.com)" "smtp.example.com")"
    SMTP_PORT="$(prompt "SMTP port" "587")"
    SMTP_ENC="$(prompt "SMTP encryption (starttls | tls | none)" "starttls")"
    SMTP_USER="$(prompt "SMTP username" "")"
    SMTP_PASS="$(prompt_secret "SMTP password / API key")"
    SMTP_FROM="$(prompt "From email address" "noreply@${DOMAIN:-example.com}")"
  fi
fi

if [[ -t 0 && "$NO_START" != "true" ]]; then
  echo ""
  v_ans="$(prompt "Enable SFU + Coturn voice/video stack? (yes/no)" "yes")"
  [[ "$v_ans" =~ ^[Nn] ]] && ENABLE_VOICE="false" || ENABLE_VOICE="true"
  if [[ "$ENABLE_VOICE" == "true" ]]; then
    echo "SFU Backend: 1) vox_str0m (embedded Rust SFU, recommended)  2) livekit (external container)"
    sfu_ans="$(prompt "Select SFU backend (1 or 2)" "1")"
    [[ "$sfu_ans" == "2" || "$sfu_ans" == "livekit" ]] && SFU_BACKEND="livekit" || SFU_BACKEND="vox_str0m"
    if [[ "$SFU_BACKEND" == "vox_str0m" && "$MODE" != "5" ]]; then
      SFU_PUBLIC_IP="$(prompt "Public IPv4 for vox_str0m ICE host candidate (blank = auto-detect)" "")"
    fi
  fi
  MAX_UPLOAD_MB="$(prompt "Max attachment upload size (MiB)" "$MAX_UPLOAD_MB")"
fi

MAX_UPLOAD_BYTES=$(( MAX_UPLOAD_MB * 1024 * 1024 ))

if [[ "$EXPERIMENTAL" == "true" ]]; then
  PROJECT_NAME="vox-exp"
  CONTAINER_PREFIX="vox-exp"
  NET_NAME="vox_exp_internal"
  DB_NAME="vox_exp"
  VOL_PG="vox_exp_pgdata"
  VOL_ATT="vox_exp_attachments"
  VOL_CADDY_DATA="caddy_exp_data"
  VOL_CADDY_CFG="caddy_exp_config"
  LOCAL_HTTP_PORT="8081"
  MAILPIT_UI_PORT="8026"
  if [[ "$PORT_EXPLICIT" != "true" && "$CUSTOM_PORT" == "8443" ]]; then
    CUSTOM_PORT="8444"
  fi
  if [[ "$MODE" == "1" ]]; then
    warn "Mode 1 binds host ports 80/443, which collides with a running production Vekko server. Consider Mode 2/3/4/5 for side-by-side testing."
  fi
else
  PROJECT_NAME="vox"
  CONTAINER_PREFIX="vox"
  NET_NAME="vox_internal"
  DB_NAME="vox"
  VOL_PG="vox_pgdata"
  VOL_ATT="vox_attachments"
  VOL_CADDY_DATA="caddy_data"
  VOL_CADDY_CFG="caddy_config"
  LOCAL_HTTP_PORT="8080"
  MAILPIT_UI_PORT="8025"
fi

# Generate strong cryptographic secrets
POSTGRES_PASSWORD="$(gen_hex32)"
VOX_JWT_ED25519_SEED="$(gen_b64_32)"
VOX_CODE_PEPPER="$(gen_hex32)"
VOX_TURN_STATIC_SECRET="$(gen_hex32)"
VOX_LIVEKIT_API_KEY="vox_$(gen_hex32 | cut -c1-12)"
VOX_LIVEKIT_API_SECRET="$(gen_hex32)"

case "$MODE" in
  1)
    VOX_PUBLIC_URL="https://${DOMAIN}"
    VOX_LIVEKIT_URL="wss://${DOMAIN}/livekit"
    TURN_HOST="$DOMAIN"
    ;;
  2)
    VOX_PUBLIC_URL="https://${DOMAIN}:${CUSTOM_PORT}"
    VOX_LIVEKIT_URL="wss://${DOMAIN}:${CUSTOM_PORT}/livekit"
    TURN_HOST="$DOMAIN"
    ;;
  3)
    VOX_PUBLIC_URL="https://${DOMAIN}"
    VOX_LIVEKIT_URL="wss://${DOMAIN}/livekit"
    TURN_HOST="$DOMAIN"
    ;;
  4)
    VOX_PUBLIC_URL="https://${DOMAIN}"
    VOX_LIVEKIT_URL="wss://${DOMAIN}/livekit"
    TURN_HOST="$DOMAIN"
    ;;
  5)
    DOMAIN="127.0.0.1"
    VOX_PUBLIC_URL="http://127.0.0.1:${LOCAL_HTTP_PORT}"
    VOX_LIVEKIT_URL="ws://127.0.0.1:7880"
    TURN_HOST="127.0.0.1"
    ;;
esac

if [[ "$ENABLE_VOICE" == "true" ]]; then
  if [[ "$EXPERIMENTAL" == "true" ]]; then
    VOX_STUN_URLS="stun:stun.l.google.com:19302"
    VOX_TURN_URLS=""
  else
    VOX_STUN_URLS="stun:${TURN_HOST}:3478"
    VOX_TURN_URLS="turn:${TURN_HOST}:3478?transport=udp,turn:${TURN_HOST}:3478?transport=tcp"
  fi
else
  VOX_STUN_URLS=""
  VOX_TURN_URLS=""
  VOX_LIVEKIT_URL=""
fi

# Backup existing .env
if [[ -f ".env" ]]; then
  ts="$(date +%Y%m%d_%H%M%S)"
  cp ".env" ".env.backup.${ts}"
  chmod 600 ".env.backup.${ts}"
  warn "Backed up existing .env to .env.backup.${ts}"
fi

# Write livekit/livekit.generated.yaml
mkdir -p livekit
cat > livekit/livekit.generated.yaml <<EOF
# Generated by setup.sh — synced with .env LiveKit credentials
port: 7880
rtc:
  tcp_port: 7881
  udp_port: 7882
  use_external_ip: $([[ "$MODE" == "5" || "$MODE" == "4" ]] && echo "false" || echo "true")
turn:
  enabled: false
keys:
  ${VOX_LIVEKIT_API_KEY}: ${VOX_LIVEKIT_API_SECRET}
logging:
  level: info
EOF
chmod 644 livekit/livekit.generated.yaml

# Write Caddyfile.generated for Modes 1, 2, 3
if [[ "$MODE" == "1" ]]; then
  cat > Caddyfile.generated <<'EOF'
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
EOF
elif [[ "$MODE" == "2" ]]; then
  cat > Caddyfile.generated <<EOF
{\$VOX_DOMAIN}:${CUSTOM_PORT} {
    tls {
        dns ${DNS_PROVIDER} {env.${DNS_ENV_KEY}}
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
EOF
elif [[ "$MODE" == "3" ]]; then
  cat > Caddyfile.generated <<'EOF'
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
EOF
fi
[[ -f "Caddyfile.generated" ]] && chmod 644 Caddyfile.generated

# Write .env
cat > .env <<EOF
# Generated by Vekko setup.sh (Mode ${MODE})
COMPOSE_FILE=docker-compose.generated.yml
COMPOSE_PROJECT_NAME=${PROJECT_NAME}

VOX_DOMAIN=${DOMAIN}
VOX_PUBLIC_URL=${VOX_PUBLIC_URL}
VOX_SERVER_NAME=${SERVER_NAME}

POSTGRES_DB=${DB_NAME}
POSTGRES_USER=vox
POSTGRES_PASSWORD=${POSTGRES_PASSWORD}

VOX_AUTO_MIGRATE=true
VOX_LOG=vekko_server=info,tower_http=info,sqlx::query=warn
VOX_LOG_FORMAT=json

VOX_JWT_ED25519_SEED=${VOX_JWT_ED25519_SEED}
VOX_CODE_PEPPER=${VOX_CODE_PEPPER}
VOX_REGISTRATION_ENABLED=true

VOX_MAX_UPLOAD_BYTES=${MAX_UPLOAD_BYTES}
VOX_ALLOW_EXECUTABLES=false

VOX_P2P_ALLOWED=true
VOX_STUN_URLS=${VOX_STUN_URLS}
VOX_TURN_URLS=${VOX_TURN_URLS}
VOX_TURN_STATIC_SECRET=${VOX_TURN_STATIC_SECRET}

VOX_SFU_BACKEND=${SFU_BACKEND}
VOX_SFU_UDP_PORT=7884
VOX_SFU_PUBLIC_IP=${SFU_PUBLIC_IP}

VOX_LIVEKIT_URL=${VOX_LIVEKIT_URL}
VOX_LIVEKIT_API_KEY=${VOX_LIVEKIT_API_KEY}
VOX_LIVEKIT_API_SECRET=${VOX_LIVEKIT_API_SECRET}

VOX_SMTP_HOST=${SMTP_HOST}
VOX_SMTP_PORT=${SMTP_PORT}
VOX_SMTP_ENCRYPTION=${SMTP_ENC}
VOX_SMTP_USERNAME=${SMTP_USER}
VOX_SMTP_PASSWORD=${SMTP_PASS}
VOX_SMTP_FROM_ADDRESS=${SMTP_FROM}
VOX_SMTP_FROM_NAME=${SERVER_NAME}
EOF

if [[ "$MODE" == "2" && -n "$DNS_ENV_KEY" ]]; then
  echo "${DNS_ENV_KEY}=${DNS_TOKEN}" >> .env
fi
if [[ "$MODE" == "3" ]]; then
  echo "CLOUDFLARE_TUNNEL_TOKEN=${CF_TUNNEL_TOKEN}" >> .env
fi
chmod 600 .env

# Write docker-compose.generated.yml
cat > docker-compose.generated.yml <<EOF
# Generated by Vekko setup.sh
services:
  postgres:
    image: postgres:17-alpine
    container_name: ${CONTAINER_PREFIX}-postgres
    restart: unless-stopped
    environment:
      POSTGRES_DB: \${POSTGRES_DB:-${DB_NAME}}
      POSTGRES_USER: \${POSTGRES_USER:-vox}
      POSTGRES_PASSWORD: \${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}
    volumes:
      - ${VOL_PG}:/var/lib/postgresql/data
    networks:
      - ${NET_NAME}
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U \${POSTGRES_USER:-vox} -d \${POSTGRES_DB:-${DB_NAME}}"]
      interval: 10s
      timeout: 5s
      retries: 5

  vox-server:
    build:
      context: ../..
      dockerfile: infrastructure/docker/Dockerfile.server
    container_name: ${CONTAINER_PREFIX}-server
    restart: unless-stopped
    depends_on:
      postgres:
        condition: service_healthy
    environment:
      VOX_BIND_ADDR: 0.0.0.0:8080
      VOX_SERVER_NAME: \${VOX_SERVER_NAME:-My Vekko Community}
      VOX_PUBLIC_URL: \${VOX_PUBLIC_URL}
      DATABASE_URL: postgres://\${POSTGRES_USER:-vox}:\${POSTGRES_PASSWORD}@postgres:5432/\${POSTGRES_DB:-${DB_NAME}}
      VOX_AUTO_MIGRATE: \${VOX_AUTO_MIGRATE:-true}
      VOX_LOG: \${VOX_LOG:-vekko_server=info,tower_http=info,sqlx::query=warn}
      VOX_LOG_FORMAT: \${VOX_LOG_FORMAT:-json}
      VOX_JWT_ED25519_SEED: \${VOX_JWT_ED25519_SEED}
      VOX_CODE_PEPPER: \${VOX_CODE_PEPPER}
      VOX_REGISTRATION_ENABLED: \${VOX_REGISTRATION_ENABLED:-true}
      VOX_ATTACHMENTS_DIR: /data/attachments
      VOX_MAX_UPLOAD_BYTES: \${VOX_MAX_UPLOAD_BYTES:-26214400}
      VOX_ALLOW_EXECUTABLES: \${VOX_ALLOW_EXECUTABLES:-false}
      VOX_P2P_ALLOWED: \${VOX_P2P_ALLOWED:-true}
      VOX_STUN_URLS: \${VOX_STUN_URLS:-}
      VOX_TURN_URLS: \${VOX_TURN_URLS:-}
      VOX_TURN_STATIC_SECRET: \${VOX_TURN_STATIC_SECRET:-}
      VOX_SFU_BACKEND: \${VOX_SFU_BACKEND:-vox_str0m}
      VOX_SFU_UDP_PORT: \${VOX_SFU_UDP_PORT:-7884}
      VOX_SFU_PUBLIC_IP: \${VOX_SFU_PUBLIC_IP:-}
      VOX_LIVEKIT_URL: \${VOX_LIVEKIT_URL:-}
      VOX_LIVEKIT_API_KEY: \${VOX_LIVEKIT_API_KEY:-}
      VOX_LIVEKIT_API_SECRET: \${VOX_LIVEKIT_API_SECRET:-}
      VOX_SMTP_HOST: \${VOX_SMTP_HOST:-}
      VOX_SMTP_PORT: \${VOX_SMTP_PORT:-587}
      VOX_SMTP_ENCRYPTION: \${VOX_SMTP_ENCRYPTION:-starttls}
      VOX_SMTP_USERNAME: \${VOX_SMTP_USERNAME:-}
      VOX_SMTP_PASSWORD: \${VOX_SMTP_PASSWORD:-}
      VOX_SMTP_FROM_ADDRESS: \${VOX_SMTP_FROM_ADDRESS:-noreply@localhost}
      VOX_SMTP_FROM_NAME: \${VOX_SMTP_FROM_NAME:-Vekko Server}
    volumes:
      - ${VOL_ATT}:/data/attachments
EOF

if [[ "$MODE" == "4" || "$MODE" == "5" || ( "$ENABLE_VOICE" == "true" && "$SFU_BACKEND" == "vox_str0m" ) ]]; then
  cat >> docker-compose.generated.yml <<'EOF'
    ports:
EOF
  if [[ "$MODE" == "4" || "$MODE" == "5" ]]; then
    cat >> docker-compose.generated.yml <<EOF
      - "127.0.0.1:${LOCAL_HTTP_PORT}:8080"
EOF
  fi
  if [[ "$ENABLE_VOICE" == "true" && "$SFU_BACKEND" == "vox_str0m" ]]; then
    cat >> docker-compose.generated.yml <<'EOF'
      - "7884:7884/udp"
EOF
  fi
fi

cat >> docker-compose.generated.yml <<EOF
    networks:
      - ${NET_NAME}
EOF

if [[ "$SMTP_MODE" == "mailpit" ]]; then
  cat >> docker-compose.generated.yml <<EOF

  mailpit:
    image: axllent/mailpit:latest
    container_name: ${CONTAINER_PREFIX}-mailpit
    restart: unless-stopped
    ports:
      - "127.0.0.1:${MAILPIT_UI_PORT}:8025"
    networks:
      - ${NET_NAME}
EOF
fi

if [[ "$ENABLE_VOICE" == "true" ]]; then
  if [[ "$SFU_BACKEND" == "livekit" ]]; then
    cat >> docker-compose.generated.yml <<EOF

  livekit:
    image: livekit/livekit-server:v1.8
    container_name: ${CONTAINER_PREFIX}-livekit
    restart: unless-stopped
    ports:
      - "7881:7881/tcp"
      - "7882:7882/udp"
EOF
    if [[ "$MODE" == "4" || "$MODE" == "5" ]]; then
      cat >> docker-compose.generated.yml <<'EOF'
      - "127.0.0.1:7880:7880"
EOF
    fi
    cat >> docker-compose.generated.yml <<EOF
    volumes:
      - ./livekit/livekit.generated.yaml:/etc/livekit.yaml:ro
    command: ["--config", "/etc/livekit.yaml"]
    networks:
      - ${NET_NAME}
EOF
  fi

  if [[ "$EXPERIMENTAL" != "true" ]]; then
    cat >> docker-compose.generated.yml <<EOF

  coturn:
    image: coturn/coturn:4.6-alpine
    container_name: ${CONTAINER_PREFIX}-coturn
    restart: unless-stopped
    network_mode: host
    volumes:
      - ./coturn/turnserver.conf:/etc/coturn/turnserver.conf:ro
    command:
      - "-c"
      - "/etc/coturn/turnserver.conf"
      - "--static-auth-secret=\${VOX_TURN_STATIC_SECRET}"
EOF
  fi
fi

if [[ "$MODE" == "1" ]]; then
  cat >> docker-compose.generated.yml <<EOF

  caddy:
    image: caddy:2-alpine
    container_name: ${CONTAINER_PREFIX}-caddy
    restart: unless-stopped
    depends_on:
      - vox-server
    ports:
      - "80:80"
      - "443:443"
    environment:
      VOX_DOMAIN: \${VOX_DOMAIN}
    volumes:
      - ./Caddyfile.generated:/etc/caddy/Caddyfile:ro
      - ${VOL_CADDY_DATA}:/data
      - ${VOL_CADDY_CFG}:/config
    networks:
      - ${NET_NAME}
EOF
elif [[ "$MODE" == "2" ]]; then
  cat >> docker-compose.generated.yml <<EOF

  caddy:
    image: ${CADDY_IMAGE}
    container_name: ${CONTAINER_PREFIX}-caddy
    restart: unless-stopped
    depends_on:
      - vox-server
    ports:
      - "${CUSTOM_PORT}:${CUSTOM_PORT}"
    environment:
      VOX_DOMAIN: \${VOX_DOMAIN}
      ${DNS_ENV_KEY}: \${${DNS_ENV_KEY}}
    volumes:
      - ./Caddyfile.generated:/etc/caddy/Caddyfile:ro
      - ${VOL_CADDY_DATA}:/data
      - ${VOL_CADDY_CFG}:/config
    networks:
      - ${NET_NAME}
EOF
elif [[ "$MODE" == "3" ]]; then
  cat >> docker-compose.generated.yml <<EOF

  caddy:
    image: caddy:2-alpine
    container_name: ${CONTAINER_PREFIX}-caddy
    restart: unless-stopped
    depends_on:
      - vox-server
    volumes:
      - ./Caddyfile.generated:/etc/caddy/Caddyfile:ro
    networks:
      - ${NET_NAME}

  cloudflared:
    image: cloudflare/cloudflared:latest
    container_name: ${CONTAINER_PREFIX}-cloudflared
    restart: unless-stopped
    depends_on:
      - caddy
    command: tunnel --no-autoupdate run
    environment:
      TUNNEL_TOKEN: \${CLOUDFLARE_TUNNEL_TOKEN}
    networks:
      - ${NET_NAME}
EOF
fi

cat >> docker-compose.generated.yml <<EOF

networks:
  ${NET_NAME}:
    driver: bridge

volumes:
  ${VOL_PG}:
  ${VOL_ATT}:
  ${VOL_CADDY_DATA}:
  ${VOL_CADDY_CFG}:
EOF

ok "Generated .env (chmod 600), docker-compose.generated.yml, and configs."
echo ""
say "==================== Setup Summary ===================="
echo "  Mode:           $MODE"
echo "  SFU Backend:    $SFU_BACKEND"
[[ "$EXPERIMENTAL" == "true" ]] && echo "  Isolation:      experimental (vox-exp-*)"
echo "  Desktop URL:    $VOX_PUBLIC_URL"
[[ "$SMTP_MODE" == "mailpit" ]] && echo "  Mailpit Inbox:  http://127.0.0.1:${MAILPIT_UI_PORT}  (6-digit signup codes)"
case "$MODE" in
  1) echo "  Firewall Ports: 80/tcp, 443/tcp, 7884/udp (vox_str0m) or 7881/tcp+7882/udp (livekit)" ;;
  2) echo "  Firewall Ports: ${CUSTOM_PORT}/tcp, 7884/udp (vox_str0m) or 7881/tcp+7882/udp (livekit)" ;;
  3) echo "  Cloudflare UI:  Point Public Hostname '${DOMAIN}' -> HTTP service 'http://caddy:8088'"
     echo "  Optional UDP:   7884/udp (vox_str0m) for direct SFU voice/video" ;;
  4) echo "  Tailscale Cmds: tailscale serve --bg --https=443 http://127.0.0.1:${LOCAL_HTTP_PORT}"
     [[ "$ENABLE_VOICE" == "true" && "$SFU_BACKEND" == "livekit" ]] && echo "                  tailscale serve --bg --https=443 --set-path /livekit http://127.0.0.1:7880" ;;
  5) echo "  Local Access:   http://127.0.0.1:${LOCAL_HTTP_PORT} (no router ports required)" ;;
esac
echo "======================================================="

if [[ "$NO_START" == "true" ]]; then
  ok "Dry-run/no-start complete. Start later with: docker compose up -d --build"
  exit 0
fi

start_ans="Y"
if [[ -t 0 ]]; then
  start_ans="$(prompt "Start Vekko Server stack now? (Y/n)" "Y")"
fi

if [[ "$start_ans" =~ ^[Yy] ]]; then
  if docker info >/dev/null 2>&1; then
    docker compose up -d --build
  elif [[ "${EUID:-$(id -u)}" -ne 0 ]] && command -v sudo >/dev/null 2>&1; then
    warn "Docker daemon requires elevated permissions for the current user (tip: sudo usermod -aG docker \"\$USER\")."
    sudo docker compose up -d --build
  else
    err "Cannot connect to Docker daemon. Add your user to the 'docker' group (sudo usermod -aG docker \"\$USER\") or run with sudo."
    exit 1
  fi
  if [[ "$MODE" == "4" ]] && command -v tailscale >/dev/null 2>&1; then
    tailscale serve --bg --https=443 "http://127.0.0.1:${LOCAL_HTTP_PORT}" || true
    if [[ "$ENABLE_VOICE" == "true" && "$SFU_BACKEND" == "livekit" ]]; then
      tailscale serve --bg --https=443 --set-path /livekit http://127.0.0.1:7880 || true
    fi
  fi
  ok "Vekko Server is starting! Check readiness: docker compose ps && docker compose logs -f vox-server"
fi
