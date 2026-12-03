/** The home scene's timeline, in seconds. Each phase is one caption of ProtocolHero. */
export const PHASES = [
  { id: 'seal', start: 0, end: 1.4 },
  { id: 'relay', start: 1.4, end: 4.4 },
  { id: 'rules', start: 4.4, end: 6.6 },
  { id: 'read', start: 6.6, end: 8.8 },
  { id: 'reply', start: 8.8, end: 12.2 },
] as const;
export const LOOP = 13.2;
