# ADR-002: Frontend UI Stack (React 19 + TypeScript + Tailwind v4)

- **Status:** Accepted (User Approved)
- **Context:** Vekko Chat needs a responsive, Discord-inspired UI with accessible modals, context menus, tooltips, keyboard navigation, dark/light themes, and smooth rendering of large message histories.
- **Decision:** Select **React 19 + TypeScript (strict) + Vite + Tailwind CSS v4 + Radix UI Primitives + Zustand + TanStack Virtual**.
- **Alternatives Considered:** **Svelte 5 (Runes) + Bits UI** (runner-up: slightly lower baseline JS heap, smaller ecosystem and fewer mature virtualization/a11y primitives); **SolidJS** (highest raw fine-grained speed, smallest ecosystem).
- **Consequences:** Fastest path to accessible, polished desktop UI components and high AI-assisted maintainability; requires disciplined use of `@tanstack/react-virtual` and Zustand selectors to keep memory/CPU low on long-running sessions.
