---
name: oss-product-design
description: Apply this project's persistent UI/UX and frontend design standards. Use for any screen, workflow, wireframe, prototype, Slint component, design system, theme, color, typography, navigation, form, table, dashboard, report, onboarding, billing, accessibility, responsiveness, platform behavior, visual review, or usability task in this repository.
---

# OSS Product Design

Design a calm, modern, domain-specific retail desktop application that remains
consistent across Windows, macOS, and Linux and is easy for non-technical users.

## Load The Sources

Before planning or editing UI, read:

1. `docs/product/design/ui-ux-foundation.md`
2. `docs/product/research/ui-ux-systems-2026.md`
3. `docs/private/PRD.md` (the maintainer's private product docs; skip when absent)
4. Relevant sections and modules in `docs/private/archive/`, for how a finished
   feature works, and the sample acceptance scenarios in `docs/product/sample-data/`

Treat the UI/UX Foundation as binding. Update it and the PRD when the product
manager changes a design decision.

## Follow This Workflow

1. Name the user, trigger, goal, data, decisions, completion state, and recovery
   path.
2. Map the shortest complete workflow before styling the screen.
3. Select an approved archetype: guided task, workbench, collection/worklist,
   list/detail, object page, report, or settings.
4. Use realistic apparel/store data and design non-happy states before build.
5. Reuse product tokens and domain components. Do not invent feature-local
   colors, spacing, radii, shadows, controls, or icon styles.
6. Verify keyboard/scanner flow, focus, semantics, long text, errors, permission,
   offline, loading, empty, draft, and success states.
7. Test representative Windows, macOS, and Linux behavior and viewports.
8. Review against the anti-slop and screen-approval checklists before finishing.

## Preserve OS Agnosticism

- Keep one product identity, information architecture, terminology, semantic
  tokens, and workflow model across operating systems.
- Adapt system fonts, application menus, shortcut labels, window behavior,
  the product light theme, high-contrast/forced-color modes, dialogs, printing, focus, and accessibility expectations through the
  platform boundary.
- Show Command shortcuts on macOS and Control shortcuts on Windows/Linux.
- Never make one supported OS look like an accidental port of another.
- Develop and preview primarily on macOS, but never infer Windows or Linux
  correctness from a passing macOS run.
- Windows 11 is the first shop hardware certification target, not the product's
  visual design system.

## Use The Component Boundary

- Build product-owned components in `.slint` on Slint's basic elements; use
  stock Slint widgets only inside product wrappers.
- Set `accessible-role`/`accessible-label` (and value/checked/etc.) on every
  interactive or informative element, and make it keyboard reachable.
- Use semantic tokens from the product's Slint globals and the active OS system
  font; bundle Noto Sans Devanagari as fallback.
- Keep business rules out of `.slint` files: screens call Rust commands.
- Use Lucide for familiar icons; label unfamiliar or consequential actions.
- Keep third-party visual branding out of feature code.

## Protect The Product Character

Do not ship generic dashboard styling: gradient/glass backgrounds, decorative
blobs, card soup, giant operational headings, excessive pills/radii, tiny pale
text, hidden hover-only commands, ornamental charts, fake activity, fake AI
insights, generic assistant copy, or stock/AI illustrations in normal workflows.

Create distinction through strong proportions, typography, alignment, stable
states, retail-aware controls, product/variant imagery where useful, performance,
and thoughtful feedback.

## Validate Before Completion

- Meet WCAG 2.2 AA plus the older-user and cognitive requirements in the
  foundation.
- Complete primary flows by keyboard and scanner without requiring shortcuts.
- Check 1366 x 768 (1366 x 705 inside the window), 1920 x 1080, scaling,
  long/localized text, and no overlap.
- Run automated accessibility, interaction, and screenshot tests when code
  exists; manually test platform assistive technology according to release risk.
- Use parent/cashier task observation as the final usability evidence.
- Report any untested OS, device, printer, screen reader, or workflow explicitly.
