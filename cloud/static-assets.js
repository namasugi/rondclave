export const SHA256_HEX = /^[a-f0-9]{64}$/;
const Q_VALUE = /^(?:0(?:\.\d{0,3})?|1(?:\.0{0,3})?)$/;
const minQ = (cur, next) => (cur === null ? next : Math.min(cur, next));

export function parseBrManifest(text) {
  const parsed = JSON.parse(text);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error("Invalid br manifest");
  return parsed;
}

function parseWeight(params) {
  let q = 1000, sawQ = false;
  for (const raw of params) {
    const param = raw.trim();
    if (!param) continue;
    const eq = param.indexOf("=");
    if (eq === -1) {
      if (param.toLowerCase() === "q") return null;
      continue;
    }
    if (param.slice(0, eq).trim().toLowerCase() !== "q") continue;
    const value = param.slice(eq + 1).trim();
    if (sawQ || !Q_VALUE.test(value)) return null;
    sawQ = true;
    q = Math.round(Number(value) * 1000);
  }
  return q;
}

function negotiateEncoding(header, hasBr) {
  if (typeof header !== "string" || !header.trim()) return "identity";
  let brQ = null, identityQ = null, wildcardQ = null;
  for (const raw of header.split(",")) {
    const [rawCoding, ...params] = raw.split(";");
    const coding = rawCoding.trim().toLowerCase();
    if (coding !== "br" && coding !== "identity" && coding !== "*") continue;
    const weight = parseWeight(params);
    if (coding === "br") brQ = minQ(brQ, weight ?? 0);
    else if (weight !== null) {
      if (coding === "*") wildcardQ = minQ(wildcardQ, weight);
      else identityQ = minQ(identityQ, weight);
    }
  }
  const effectiveBr = brQ ?? wildcardQ ?? 0;
  if (hasBr && effectiveBr > 0 && (identityQ === null || identityQ <= effectiveBr)) return "br";
  return (identityQ ?? wildcardQ ?? 1000) === 0 ? "reject" : "identity";
}

function ifNoneMatchMatches(header, etag) {
  if (typeof header !== "string" || !etag) return false;
  const trimmed = header.trim();
  if (trimmed === "*") return true;
  const strong = `"${etag}"`, weak = `W/${strong}`;
  return trimmed.split(",").some(item => {
    const t = item.trim();
    return t === strong || t === weak;
  });
}

export function staticAssetResponse(req, url, asset, baseHeaders) {
  const hasBr = asset.br != null && asset.br.byteLength > 0;
  const eligible = hasBr || Boolean(asset.etag);
  const accept = typeof req.cf?.clientAcceptEncoding === "string" ? req.cf.clientAcceptEncoding : req.headers.get("Accept-Encoding");
  const encoding = eligible ? negotiateEncoding(accept, hasBr) : "identity";
  if (encoding === "reject") {
    return new Response(null, { status: 406, headers: { ...baseHeaders, "Cache-Control": "no-store", "Vary": "Accept-Encoding" } });
  }
  const h = { ...baseHeaders, "Content-Type": asset.type };
  if (eligible) h["Vary"] = "Accept-Encoding";
  // Some browsers do not match wss: against an https: 'self' source.
  if (asset.isHtml) {
    h["Content-Security-Policy"] = h["Content-Security-Policy"]
      .replace("connect-src 'self'", `connect-src 'self' wss://${url.host}`)
      .replace("script-src 'self'", "script-src 'self' 'wasm-unsafe-eval'");
  }
  if (asset.etag) {
    h["Cache-Control"] = "private, no-cache";
    h["ETag"] = `W/"${asset.etag}"`;
  }
  // Ask intermediaries not to recompress pre-encoded Brotli responses (including 304).
  if (encoding === "br") {
    h["Cache-Control"] = h["Cache-Control"] ? `${h["Cache-Control"]}, no-transform` : "no-store, no-transform";
  }
  if (asset.etag && ifNoneMatchMatches(req.headers.get("If-None-Match"), asset.etag)) {
    return new Response(null, { status: 304, headers: h });
  }
  if (encoding === "br") {
    h["Content-Encoding"] = "br";
    return new Response(asset.br, { status: 200, headers: h, encodeBody: "manual" });
  }
  return new Response(asset.raw, { status: 200, headers: h });
}
