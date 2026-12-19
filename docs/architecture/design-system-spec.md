# Vekko Chat Design System Specification (Baseline)

> **Status:** Implemented in Phase 2 — UI Foundation (`apps/desktop/src/styles/tokens.css` & `apps/desktop/src/components/ui/`).

---

## 1. Visual Identity

Vekko Chat uses a distinct **Obsidian & Vivid Teal** identity (dark-first for long sessions, with an **Alabaster** light theme). It adopts Discord-familiar spatial ergonomics without copying Discord's Blurple palette or iconography.

---

## 2. Color Tokens

### Dark Theme — Obsidian (`[data-theme="dark"]`, Default)
| Token | Hex | Usage |
| :--- | :--- | :--- |
| `--vekko-bg-canvas` | `#0B0E14` | Deepest rail / window frame |
| `--vekko-bg-sidebar` | `#111622` | Channel / DM sidebar |
| `--vekko-bg-surface` | `#161C2B` | Main chat & content surface |
| `--vekko-bg-elevated` | `#1E263A` | Cards, popovers, modals, hover states |
| `--vekko-border-subtle` | `#263047` | Hairline dividers & card borders |
| `--vekko-text-primary` | `#F1F5F9` | Primary headings & message text |
| `--vekko-text-secondary` | `#94A3B8` | Timestamps, secondary labels |
| `--vekko-text-muted` | `#64748B` | Placeholders, disabled labels |

### Light Theme — Alabaster (`[data-theme="light"]`)
| Token | Hex | Usage |
| :--- | :--- | :--- |
| `--vekko-bg-canvas` | `#E8EDF4` | Server rail |
| `--vekko-bg-sidebar` | `#F1F5F9` | Channel / DM sidebar |
| `--vekko-bg-surface` | `#FFFFFF` | Main chat & content surface |
| `--vekko-bg-elevated` | `#F8FAFC` | Cards, modals, elevated panels |
| `--vekko-border-subtle` | `#CBD5E1` | Hairline dividers |
| `--vekko-text-primary` | `#0F172A` | Primary text |
| `--vekko-text-secondary` | `#475569` | Secondary labels |
| `--vekko-text-muted` | `#94A3B8` | Placeholders |

### Brand & Semantic Accents
| Token | Hex | Usage |
| :--- | :--- | :--- |
| `--vekko-accent` | `#14B8A6` | Primary actions, active pills, brand mark |
| `--vekko-accent-hover` | `#2DD4BF` | Hover / active highlight |
| `--vekko-accent-subtle` | `rgba(20, 184, 166, 0.14)` | Selected channel / active badge tint |
| `--vekko-success` | `#22C55E` | Online status, connected voice, passing checks |
| `--vekko-warning` | `#F59E0B` | Idle status, TURN fallback notice |
| `--vekko-danger` | `#EF4444` | DND status, disconnect, destructive actions |

---

## 3. Typography, Spacing & Radii

- **UI Font:** `'Inter', 'Segoe UI Variable', system-ui, -apple-system, sans-serif`
- **Monospace Font:** `'JetBrains Mono', 'Cascadia Code', ui-monospace, monospace`
- **Spacing Scale:** 4px base unit (`4px`, `8px`, `12px`, `16px`, `24px`, `32px`).
- **Radii:** `--vekko-radius-sm: 6px`, `--vekko-radius-md: 10px`, `--vekko-radius-lg: 14px`, `--vekko-radius-pill: 9999px`.


---

## 4. Reusable Component Catalog (`apps/desktop/src/components/ui/`)

| Component | Primitive / Base | Purpose |
| :--- | :--- | :--- |
| `Button` | Native `<button>` | `primary`, `secondary`, `ghost`, `danger`, `icon` variants + `loading` state |
| `Input` | Native `<input>` | Label, leading icon, error alert (`aria-invalid`), helper text |
| `Switch` | `@radix-ui/react-switch` | Accessible binary toggle |
| `Modal` / `ConfirmDialog` | `@radix-ui/react-dialog` | Focus-trapped dialogs & destructive confirmations |
| `Tooltip` | `@radix-ui/react-tooltip` | Delayed hover/focus hints |
| `DropdownMenu` | `@radix-ui/react-dropdown-menu` | Community header & status selector menus |
| `ContextMenu` | `@radix-ui/react-context-menu` | Right-click menus on messages & members |
| `Avatar` | Custom + presence dot | Initials/image, `xs`–`lg` sizes, speaking ring |
| `ServerIcon` | Custom + `Tooltip` | Community rail item with active pill & unread badge |
| `ChannelItem` | Custom | Text (`#`) / Voice channel row with unread & count |
| `MessageCard` | Custom + `ContextMenu` | Reply snippet, reactions, hover actions, compact/comfortable density |
| `VoiceControls` | Custom + `Tooltip` | Mute, Deafen, Camera, Screen Share, Disconnect |
| `StateViews` | Custom | `LoadingState`, `ErrorState` (with Retry), `EmptyState` |

## 5. Responsive Layout Breakpoints

- **Desktop Default (`≥ 1024px / lg`):** Server Rail (`68px`) + Channel/DM Sidebar (`240px`) + Main Stage (`flex-1`) + Member List (`240px`, collapsible).
- **Compact Window (`< 1024px`):** Member List auto-hides to preserve main message/voice stage width; Settings modal adapts to stacked category tabs below `640px`.
