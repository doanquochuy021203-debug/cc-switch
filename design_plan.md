# Đặc tả Thiết kế: Quản lý, Việt hoá & Đồng bộ Skills / Sub-agents / Plugins trên CC Switch

> [!IMPORTANT]
> Toàn bộ file gốc (`SKILL.md`, `AGENT.md`, và thư mục cache của các Plugin) trên ổ cứng **được giữ nguyên ngôn ngữ gốc (Anh/Trung)** để các AI Agent đọc prompt chuẩn xác nhất. Lớp dịch Tiếng Việt, tóm tắt công dụng và ghi chú cá nhân được lưu riêng trong SQLite của CC Switch để hiển thị & tìm kiếm trên giao diện quản lý.

---

## 1. Kiến trúc tổng thể đã chốt

```mermaid
flowchart TD
    subgraph Sources["Nguồn thu thập trên máy & chợ"]
        S1["Skills rời<br/>(&lt;agent&gt;/skills/*, Repos, skills.sh, ZIP)"]
        S2["Plugins đã cài<br/>(Claude, Antigravity, Codex, Grok, Pi, MCode, OpenClaw)"]
        S3["Sub-agents rời & trong Plugin<br/>(agents/*.md)"]
    end

    subgraph Core["Kho trung tâm CC Switch (SSOT + SQLite)"]
        SSOT["Kho file gốc SSOT<br/>(~/.cc-switch/skills & ~/.cc-switch/agents)"]
        Editor["Trình Sửa / Tạo / Xoá<br/>(CodeMirror + Cây thư mục + Diff bảo vệ)"]
        Trans["Bộ máy Dịch & Giải thích Tiếng Việt<br/>(Google Translate free cache + AI Provider ghim riêng)"]
    end

    subgraph Targets["Đồng bộ tự động sang mọi AI Agent đang dùng"]
        T1["Agent gốc đã bật Plugin<br/>(Đánh dấu 🧩 Đã có qua Plugin - Không copy trùng)"]
        T2["Agent khác dùng Symlink/Junction<br/>(Claude, Codex, Gemini, OpenCode...)"]
        T3["Agent dùng chế độ Copy<br/>(Antigravity, WSL... tự copy đè ngay khi Lưu)"]
        T4["Agent không hỗ trợ Sub-agent<br/>(Tuỳ chọn xuất Sub-agent dưới dạng Skill)"]
    end

    S1 --> SSOT
    S2 -->|"Tự quét skills/ & agents/<br/>Gộp thông minh theo nội dung"| SSOT
    S3 --> SSOT
    SSOT <--> Editor
    SSOT --> Trans
    SSOT --> T1
    SSOT --> T2
    SSOT --> T3
    SSOT --> T4
```

---

## 2. Chi tiết 5 trụ cột thiết kế

### Trụ cột A — Việt hoá toàn diện & Lớp dịch thông minh
1. **Ngôn ngữ giao diện Tiếng Việt (`vi`)**:
   - Bổ sung [vi.json](file:///c:/Workspace/opensource/cc-switch/src/i18n/locales/vi.json), đăng ký `vi` tại [languages.ts](file:///c:/Workspace/opensource/cc-switch/src/i18n/languages.ts), [settings.rs](file:///c:/Workspace/opensource/cc-switch/src-tauri/src/settings.rs) và menu khay hệ thống [tray.rs](file:///c:/Workspace/opensource/cc-switch/src-tauri/src/tray.rs).
2. **Dịch nhanh mô tả ngắn (0 token, tự động)**:
   - Rust backend gọi Google Translate miễn phí (hỗ trợ đi qua Global Proxy của CC Switch nếu có) để dịch `description` của **Skills** (Đã cài, Kho, `skills.sh`), **Sub-agents**, và **Plugins** (Đã cài & Khám phá).
   - Lưu cache bền vững trong SQLite theo `source_hash` (chỉ dịch lại khi câu gốc thay đổi). Với danh sách chợ hàng nghìn mục, chỉ dịch tự động các dòng đang hiển thị trên màn hình (viewport).
   - **Khắc phục chợ `skills.sh` thiếu mô tả**: Tự động tải ngầm phần đầu `SKILL.md` từ GitHub cho các dòng đang hiển thị ở [SkillsPage.tsx](file:///c:/Workspace/opensource/cc-switch/src/components/skills/SkillsPage.tsx) để lấy `description` rồi dịch sang Tiếng Việt.
3. **AI giải thích sâu & Dịch tài liệu Markdown**:
   - Khi bấm xem chi tiết / mở trình sửa một Skill hoặc Sub-agent: có nút **"Dịch tài liệu / AI giải thích công dụng & cách gọi"**.
   - Nguồn AI: Mặc định lấy Provider đang hoạt động (ưu tiên model nhẹ/nhanh), kèm mục cài đặt cho phép **ghim cố định 1 Provider + Model riêng** (ví dụ Gemini Flash / Haiku) chuyên dùng cho dịch & giải thích.
4. **Hiển thị, Tìm kiếm & Ghi chú cá nhân**:
   - Giữ nguyên **tên lệnh gốc** (`name`) để dễ gõ `/skill` trong agent.
   - Dòng mô tả hiển thị **Tiếng Việt** làm chính (di chuột xem câu gốc tiếng Anh).
   - Thanh tìm kiếm khớp đồng thời cả Tiếng Việt lẫn Tiếng Anh.
   - Cho phép bấm sửa tay / ghim **Mô tả hoặc Ghi chú Tiếng Việt cá nhân** (`custom_vi_note`), đánh dấu khoá để dịch tự động không bao giờ ghi đè.

---

### Trụ cột B — Đồng bộ Skill xuyên Agent & Trích xuất từ Plugin
1. **Tự động gom `skills/` từ mọi Plugin đã cài**:
   - Mở rộng bộ quét tại [skill.rs](file:///c:/Workspace/opensource/cc-switch/src-tauri/src/services/skill.rs) kết hợp dữ liệu `install_path` từ [plugin_manager/mod.rs](file:///c:/Workspace/opensource/cc-switch/src-tauri/src/services/plugin_manager/mod.rs) (Claude Code, Antigravity, Codex, Grok/Cursor, Pi, MCode, OpenClaw).
   - Tự động đưa các skill trong Plugin vào kho quản lý chung SSOT và tự cập nhật SSOT khi Plugin gốc lên phiên bản mới.
2. **Chống trùng lặp thông minh trên Agent gốc**:
   - Trên chính Agent đang bật Plugin đó: ô ma trận hiển thị trạng thái **`🧩 Đã có qua Plugin`** và **không** tạo symlink/copy trùng vào thư mục `skills/` rời của agent đó. (Nếu sau này bạn tắt/gỡ Plugin trên agent gốc, có thể bật lại như skill rời bình thường).
   - Trên tất cả các Agent còn lại (kể cả 11+ Agent không hỗ trợ Plugin hoặc Agent khác chợ Plugin): đồng bộ bình thường.
3. **Xử lý trùng tên giữa nhiều nguồn**:
   - Nếu trùng tên thư mục và **cùng nội dung / cùng tên Plugin gốc** (lấy bản mới hơn): gộp làm 1 dòng duy nhất, đánh dấu `🧩` trên tất cả các Agent đã cài Plugin đó.
   - Nếu trùng tên nhưng **khác nội dung / khác nguồn**: tự động đặt thư mục có tiền tố `<tên-plugin>--<tên-skill>` để giữ trọn cả hai mà không đè nhau.
4. **Chế độ "Tự động đồng bộ mọi Agent đang dùng"**:
   - Bổ sung công tắc **Auto-sync** cho các Agent đã cài trên máy (cài skill mới, có plugin mới, hoặc cài thêm AI Agent mới đều tự động đồng bộ, vẫn cho phép tắt ngoại lệ từng ô) + nút **"Đồng bộ tất cả ngay"** 1 chạm trên thanh công cụ [UnifiedSkillsPanel.tsx](file:///c:/Workspace/opensource/cc-switch/src/components/skills/UnifiedSkillsPanel.tsx).

---

### Trụ cột C — Sửa, Tạo mới & Xoá an toàn (CRUD)
1. **Trình Sửa & Tạo mới đầy đủ trong app**:
   - Form sửa nhanh `name`, `description` gốc + ô Ghi chú Tiếng Việt.
   - Tích hợp [MarkdownEditor.tsx](file:///c:/Workspace/opensource/cc-switch/src/components/MarkdownEditor.tsx) sửa trực tiếp `SKILL.md` / `AGENT.md` kèm khung xem song song bản dịch/giải thích Tiếng Việt.
   - Cây thư mục bên cạnh để xem, sửa, thêm, xoá các file phụ (`references/`, `scripts/`, v.v.).
   - Nút **"Tạo Skill mới"** trong menu `+ Thêm`.
   - **Đồng bộ tức thì khi Lưu**: Ngay khi bấm Lưu, backend tự động copy đè lại sang toàn bộ các Agent đang bật dùng chế độ `Copy` (như Antigravity, WSL) để không bao giờ bị lệch bản cũ.
2. **Bảo vệ bản sửa tay & Xoá an toàn**:
   - **Sửa skill của Plugin**: Tự động tách thành **"Bản tuỳ chỉnh riêng (Local Override)"** trong SSOT (không đụng vào thư mục cache của Plugin).
   - **Cập nhật khi đã sửa tay**: Khi có bản cập nhật mới từ GitHub hoặc Plugin, hiển thị cảnh báo kèm khung xem **Diff** trước khi cho phép ghi đè.
   - **Xoá skill thường**: Chuyển vào Thùng rác / Backup (`~/.cc-switch/skill-backups`) để khôi phục được, đồng thời bổ sung nút **Xoá vĩnh viễn**.
   - **Xoá skill thuộc Plugin**: Tắt đồng bộ ở mọi Agent khác và đưa vào bộ lọc **"Đã ẩn"** (có thể bỏ ẩn bất cứ lúc nào, kèm nút mở nhanh trang Plugins nếu muốn gỡ cả Plugin gốc).

---

### Trụ cột D — Quản lý & Đồng bộ Sub-agents (`agents/*.md`)
- Thêm tab **Sub-agents** ngay trong khu vực quản lý Skills ([UnifiedSkillsPanel.tsx](file:///c:/Workspace/opensource/cc-switch/src/components/skills/UnifiedSkillsPanel.tsx)):
  - Quét toàn bộ Sub-agents rời (`~/.claude/agents/`, `~/.config/opencode/agents/`, `~/.gemini/config/agents/`, `~/.copilot/agents/`, `~/.cursor/agents/`...) và Sub-agents đi kèm bên trong các Plugin đã cài.
  - Hỗ trợ đầy đủ: **Dịch Tiếng Việt + AI giải thích công dụng + Trình Sửa / Tạo mới / Xoá**.
  - **Đồng bộ thông minh**: Với các ứng dụng có hỗ trợ `agents/`, tự động lọc/chuẩn hoá các trường YAML frontmatter (`model`, `tools`) không tương thích khi đồng bộ chéo; với các ứng dụng **không hỗ trợ Sub-agent**, cung cấp tuỳ chọn **"Đồng bộ dưới dạng Skill"** để mọi AI Agent đều tận dụng được.

---

## 3. Lộ trình triển khai đề xuất (4 Giai đoạn)

| Giai đoạn | Hạng mục chính | Kết quả kiểm chứng được ngay |
| :--- | :--- | :--- |
| **Phase 1** | **Việt hoá giao diện (`vi.json`) & Bộ máy Dịch + Cache SQLite** | Toàn bộ CC Switch có Tiếng Việt; Skills, Plugins và `skills.sh` tự hiện mô tả Tiếng Việt + ghi chú cá nhân + tìm kiếm song ngữ + AI giải thích chi tiết. |
| **Phase 2** | **Trình Sửa / Tạo mới / Xoá Skill & Auto-resync Copy mode** | Tạo mới, sửa `SKILL.md` + file phụ ngay trong app, xem song song Tiếng Việt, lưu xong tự cập nhật ngay cho cả Antigravity; xoá thường / xoá vĩnh viễn / xem Diff trước khi update. |
| **Phase 3** | **Trích xuất Skill từ Plugin & Auto-Sync xuyên Agent** | Tự gom skill từ mọi Plugin đã cài, hiển thị `🧩 Đã có qua Plugin` chống trùng trên agent gốc, gộp thông minh khi trùng tên, chế độ Auto-sync mọi agent đang dùng. |
| **Phase 4** | **Tab Quản lý & Đồng bộ Sub-agents (`agents/*.md`)** | Quản lý, dịch Tiếng Việt, sửa/tạo/xoá và đồng bộ Sub-agents xuyên app (kèm chuyển đổi sang Skill cho app không hỗ trợ Sub-agent). |
