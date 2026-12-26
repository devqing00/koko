$ErrorActionPreference = "Stop"

Write-Host "==> Building Koko Desktop frontend..." -ForegroundColor Cyan
Set-Location $PSScriptRoot
npm install
npm test
npm run build

Write-Host "==> Building Koko MCP server..." -ForegroundColor Cyan
Push-Location (Join-Path $PSScriptRoot "..\mcp")
npm install
npm run build
npm test
Pop-Location

Write-Host "==> Building Windows x64 Tauri app + NSIS installer..." -ForegroundColor Cyan
npx tauri build --target x86_64-pc-windows-msvc

Write-Host "==> Done! Check src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis\" -ForegroundColor Green
