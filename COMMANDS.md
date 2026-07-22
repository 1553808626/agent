# Relay — 启动与打包命令汇总

> 本文档从 `README.md` 中提取，汇总了 Relay 项目的前后端启动、桌面端和移动端打包等命令。

---

## 目录

1. [后端启动](#1-后端启动)
2. [前端启动](#2-前端启动)
3. [桌面端启动与打包](#3-桌面端启动与打包)
4. [移动端工程生成与同步](#4-移动端工程生成与同步)
5. [其他命令](#5-其他命令)

---

## 1. 后端启动

在项目**根目录**执行：

```bash
cargo run -p agent-server
```

默认监听地址为 `http://127.0.0.1:9000`。

检查服务是否启动成功：

```bash
curl http://127.0.0.1:9000/api/v1/health
```

预期响应：

```json
{"status":"ok","version":"0.1.0","built_in_provider":false}
```

### 后端环境变量（可选）

可参考 `.env.example` 设置，例如：

```bash
export AGENT_WORKSPACE_ROOT="$HOME/projects"
export AGENT_BIND="127.0.0.1:9000"
```

---

## 2. 前端启动

```bash
cd clients/app
npm install
npm run dev
```

默认开发地址为 `http://127.0.0.1:5173`。

### 前端生产构建

```bash
cd clients/app
npm run build
```

---

## 3. 桌面端启动与打包

> 先启动后端，再执行以下命令。

### 启动桌面端（开发模式）

```bash
cd clients/app
npm run desktop
```

### 构建桌面安装包

```bash
cd clients/app
npm run desktop:build
```

桌面端使用 Tauri 封装，支持 Windows、macOS 和 Linux。

---

## 4. 移动端工程生成与同步

> 移动端使用 Capacitor 包装 React 客户端，生成 iOS/Android 原生工程。

### 首次生成平台工程

```bash
cd clients/app

# 生成 iOS 工程（需 macOS + Xcode）
npx cap add ios

# 生成 Android 工程（需 Android Studio + SDK）
npx cap add android
```

### 构建并同步

```bash
cd clients/app
npm run build
npm run mobile:sync
```

移动端连接桌面 `agent-server` 后，操作的是桌面 tmux 和桌面文件系统。前端构建时可通过 `VITE_AGENT_API` 指定后端地址。

---


/

## 5. 其他命令

### 后端格式化

```bash
cargo fmt --all
```

### 后端测试

```bash
cargo test --workspace
```

### 后端静态检查

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

---

> 文档基于 `README.md` 整理生成，原始文档保持不动。
