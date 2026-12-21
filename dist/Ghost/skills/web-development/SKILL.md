---
name: web-development
description: Frontend and full-stack web development: HTML/CSS/JS, React, APIs, and deployment
allowed-tools: ["Read", "Write", "Edit", "Glob", "Grep", "Bash"]
---

Build and maintain web applications.

## Project setup
- Use the project's existing framework (React / Vue / Svelte / vanilla)
- Check package.json before adding dependencies; prefer existing choices
- Follow existing code style (Prettier config, ESLint rules)

## Component development
1. Read existing similar components before creating new ones
2. Props: type all props; mark required vs. optional with defaults
3. State: local state for UI-only; store/context for shared state
4. Effects: cleanup subscriptions and timers on unmount
5. Accessibility: semantic HTML, ARIA where native semantics are insufficient

## Styling
- Mobile-first; test at 375px, 768px, 1440px breakpoints
- CSS custom properties for colours, spacing, and typography tokens
- Avoid hardcoded values that bypass the design system
- Dark mode: prefers-color-scheme media query or data-theme attribute

## API integration
- Never expose API keys in client-side code
- Handle loading, error, and empty states for every data fetch
- Optimistic updates where appropriate; revert on failure
- Rate-limit awareness: implement exponential backoff for retries

## Performance
- Lazy-load routes and heavy components
- Images: width + height attributes to prevent layout shift; loading="lazy" for below-fold
- Core Web Vitals targets: LCP < 2.5s, FID < 100ms, CLS < 0.1

## Deployment
- Environment variables: .env.example committed; actual .env gitignored
- Build output: dist/ or uild/; verify no source maps in production
- Preview deploy on PR; production deploy on merge to main
