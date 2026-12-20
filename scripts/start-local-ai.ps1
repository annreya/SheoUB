param(
    [int]$Threads = 4,
    [int]$Context = 4096,
    [int]$Port = 11434
)

$ErrorActionPreference = 'Stop'

if ($env:SHEO_DATA_DIR) {
    $dataDir = $env:SHEO_DATA_DIR
} else {
    $dataDir = Join-Path $env:APPDATA 'sheou\SheoUB\data'
}

$aiDir = Join-Path $dataDir 'ai'
$server = Join-Path $aiDir 'llama\llama-server.exe'
$model = Join-Path $aiDir 'qwen2.5-0.5b-instruct-q4_k_m.gguf'

if (-not (Test-Path $server)) {
    Write-Host "llama-server not found: $server"
    exit 1
}
if (-not (Test-Path $model)) {
    Write-Host "Model not found: $model"
    exit 1
}

function Test-AiServer {
    try {
        $response = Invoke-WebRequest -Uri "http://127.0.0.1:$Port/health" -UseBasicParsing -TimeoutSec 2
        return $response.StatusCode -eq 200
    } catch {
        return $false
    }
}

if (Test-AiServer) {
    Write-Host "Local AI is already running: http://127.0.0.1:$Port/v1"
    exit 0
}

$outLog = Join-Path $aiDir 'llama-server.out.log'
$errLog = Join-Path $aiDir 'llama-server.err.log'
$arguments = @(
    '-m', $model,
    '--host', '127.0.0.1',
    '--port', "$Port",
    '-c', "$Context",
    '-t', "$Threads",
    '--alias', 'qwen2.5-0.5b-instruct'
)

Start-Process -FilePath $server -ArgumentList $arguments -WindowStyle Hidden `
    -RedirectStandardOutput $outLog -RedirectStandardError $errLog | Out-Null

for ($i = 0; $i -lt 30; $i++) {
    Start-Sleep -Seconds 1
    if (Test-AiServer) {
        Write-Host "Local AI started: http://127.0.0.1:$Port/v1 (model qwen2.5-0.5b-instruct)"
        exit 0
    }
}

Write-Host "Local AI did not start in time. Check $errLog"
exit 1
