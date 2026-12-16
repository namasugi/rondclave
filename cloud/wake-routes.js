// Shared by the Hub, its private router and the offline config generator.
export const validAgent = id => typeof id === "string" && id !== "boss" && /^[a-z0-9_-]{1,48}$/.test(id);

export function wakeAgents(value) {
  // A pre-existing, unrestricted custom binding may omit this variable.
  // An explicit empty or malformed list must never widen the scope.
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || !value.every(validAgent) || new Set(value).size !== value.length) return [];
  return value;
}
