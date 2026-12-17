// Stateless Streamable HTTP, one JSON reply per call. No server-initiated
// requests, sessions, redirects, SSE stream or fallback to browser cookies.
const versions = ["2025-11-25", "2025-06-18", "2025-03-26"];
const object = v => v !== null && typeof v === "object" && !Array.isArray(v);
const error = (code, message) => ({ jsonrpc: "2.0", error: { code, message } });

export function inboxMcp(req, headers, parse, execute) {
  return mcp(req, headers, parse, execute, false);
}

export function remoteMcp(req, headers, parse, execute, authenticate) {
  return mcp(req, headers, parse, execute, authenticate);
}

async function mcp(req, headers, parse, execute, authenticate) {
  const remote = typeof authenticate === "function";
  const reject = (status, body, extra = {}) =>
    Response.json(body, { status, headers: { ...headers, ...extra } });
  const unauthorized = () => reject(401, error(-32001, "Unauthorized"),
    { "WWW-Authenticate": remote ? 'Bearer realm="Rondclave MCP"' : 'Bearer realm="Rondclave Inbox"' });
  if (req.method !== "POST")
    return new Response(null, { status: 405, headers: { ...headers, Allow: "POST" } });
  if (new URL(req.url).search || req.headers.has("Cookie"))
    return reject(400, error(-32600, "Use a bearer header only"));
  const bearer = req.headers.get("Authorization");
  const pattern = remote ? /^Bearer rm1_[0-9a-f]{140}$/ : /^Bearer ri1_[0-9a-f]{64}$/;
  if (!pattern.test(bearer)) return unauthorized();
  if (remote && !await authenticate(bearer.slice(7))) return unauthorized();
  if (req.headers.get("Content-Type")?.split(";")[0].trim().toLowerCase() !== "application/json")
    return reject(415, error(-32600, "Expected application/json"));
  const types = (req.headers.get("Accept") || "").toLowerCase().split(",")
    .filter(t => !/;\s*q\s*=\s*0(?:\.0*)?\s*(?:;|$)/.test(t))
    .map(t => t.split(";")[0].trim());
  const accepts = type => types.includes(type) || (remote &&
    (types.includes("*/*") || types.includes(type.split("/")[0] + "/*")));
  if (!accepts("application/json") || !accepts("text/event-stream"))
    return reject(406, error(-32600, "Accept application/json and text/event-stream"));
  const version = req.headers.get("MCP-Protocol-Version");
  if (version !== null && !versions.includes(version))
    return reject(400, error(-32600, "Unsupported MCP version"));
  let frame;
  try { frame = await parse(req); }
  catch (e) {
    return e instanceof RangeError ? reject(413, error(-32600, "Request too large"))
      : reject(400, error(-32700, "Parse error"));
  }
  if (!object(frame) || frame.jsonrpc !== "2.0" || typeof frame.method !== "string" ||
      "result" in frame || "error" in frame || ("params" in frame && !object(frame.params)) ||
      ("id" in frame ? !Number.isSafeInteger(frame.id) &&
        !(typeof frame.id === "string" && frame.id.length <= 128)
        : !frame.method.startsWith("notifications/")))
    return reject(400, error(-32600, "Invalid Request"));
  if (frame.method === "initialize") {
    if (typeof frame.params?.protocolVersion !== "string")
      return reject(400, error(-32602, "Missing protocolVersion"));
    // HTTP replaced the legacy SSE-only transport in March 2025.
    if (!versions.includes(frame.params.protocolVersion))
      frame.params.protocolVersion = versions[0];
  }
  try {
    const auth = remote ? "remote_mcp" : "inbox_mcp";
    const response = await execute({ auth, token: bearer.slice(7), op: auth, args: frame });
    if (response.status === 401) return unauthorized();
    const payload = await response.json();
    if (!response.ok) {
      if (response.status >= 500 || frame.method !== "tools/call")
        return reject(503, error(-32603, "Unavailable"));
      // Domain failures rolled back in the Hub before becoming tool errors.
      return Response.json({ jsonrpc: "2.0", id: frame.id, result: {
        isError: true, content: [{ type: "text", text: JSON.stringify(payload) }],
      } }, { headers });
    }
    if (!("id" in frame)) return new Response(null, { status: 202, headers });
    return Response.json(payload, { headers });
  } catch { return reject(503, error(-32603, "Unavailable")); }
}
