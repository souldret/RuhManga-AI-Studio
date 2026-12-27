# Interactive Editor Tools & Keyboard Shortcuts

## 1. Tool Palette (`apps/desktop/src/features/editor/panels/EditorToolbar.tsx`)

| Shortcut | Tool ID | Turkish Label | Behavior |
|---|---|---|---|
| `V` | `select` | Seçim ve Dönüştürme | Select, drag, resize, and rotate regions or text layers via Konva `<Transformer>`. |
| `H` / `Space+Drag` | `pan` | Görünümü Kaydır (Pan) | Smooth canvas panning (also middle-mouse drag). |
| `T` | `text` | Metin Katmanı Ekle / Düzenle | Drag a rectangle to create a new manual Turkish text layer, or select existing text layers. |
| `B` | `brush` | Maske Fırçası | Continuous interpolated brush painting pixels into `user_added` removal mask. |
| `E` | `eraser` | Maske Silgisi | Erases pixels from removal mask (`user_removed`). |
| `P` | `protect` | Çizim Koruma Fırçası | Paints green artwork-protection pixels that block cleaning and clone stamp. |
| `M` | `rect_select` | Dikdörtgen Maske Seçimi | Applies rectangle selection (`add_to_mask`, `subtract_from_mask`, `protect_area`, `unprotect_area`, `replace_mask`). |
| `L` | `polygon_select` | Çokgen (Poligon) Seçimi | Click vertices, double-click or click start vertex to close; right-click or `Esc` cancels. |
| `S` | `clone` | Klonlama Damgası | `Alt+Click` sets source anchor crosshair; dragging paints a non-destructive RGBA artwork patch. |
| `R` | `add_region` | Yeni Metin Bölgesi Ekle | Drag a bounding box to create a manual detection region. |

## 2. Global Editor Shortcuts (Input-Focus Safe)

All single-key shortcuts are automatically suppressed whenever focus is inside `<input>`, `<textarea>`, `<select>`, or `contentEditable` elements (`isEditableInputElement`).

- `Ctrl+Z`: Undo (`undo_editor_command`)
- `Ctrl+Shift+Z` / `Ctrl+Y`: Redo (`redo_editor_command`)
- `Ctrl+S`: Save document atomically (`save_editor_document`)
- `Ctrl+0` / `Ctrl+1`: Fit page / 100% zoom
- `Delete`: Delete selected unlocked text layer
- `?`: Open/close Turkish Keyboard Shortcuts modal
