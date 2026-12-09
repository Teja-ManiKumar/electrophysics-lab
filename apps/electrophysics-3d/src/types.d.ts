// Ambient declarations for repo-local ESM packages & JSON vaults imported via Vite aliases.
declare module '@physics/*';
declare module '@quantum/*';
declare module '@chip/*';
declare module '@reflib/*.json' {
  const value: any;
  export default value;
}