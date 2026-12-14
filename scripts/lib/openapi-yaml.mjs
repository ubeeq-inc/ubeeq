/**
 * Zero-dependency deterministic YAML 1.2 parser and canonical JSON serializer
 * tailored for OpenAPI 3.1 contract specifications (Node >= 22.5.0).
 */

export class YamlParseError extends Error {
  constructor(message, lineNumber) {
    super(lineNumber !== undefined ? `YAML parse error at line ${lineNumber}: ${message}` : `YAML parse error: ${message}`);
    this.name = "YamlParseError";
    this.lineNumber = lineNumber;
  }
}

const isWhitespace = (ch) => ch === " " || ch === "\t";

const setOwnProperty = (target, key, value) => {
  if (key === "__proto__") {
    Object.defineProperty(target, key, {
      value,
      enumerable: true,
      configurable: true,
      writable: true
    });
  } else {
    target[key] = value;
  }
};

const stripInlineComment = (line) => {
  let inSingle = false;
  let inDouble = false;
  let escaped = false;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (inDouble) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === "\"") {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      if (ch === "'") {
        if (line[i + 1] === "'") {
          i += 1;
        } else {
          inSingle = false;
        }
      }
      continue;
    }
    if (ch === "'") {
      inSingle = true;
    } else if (ch === "\"") {
      inDouble = true;
    } else if (ch === "#" && (i === 0 || isWhitespace(line[i - 1]))) {
      return line.slice(0, i).replace(/[ \t]+$/, "");
    }
  }
  return line.replace(/[ \t]+$/, "");
};

const parseDoubleQuoted = (raw, lineNumber) => {
  let out = "";
  let i = 1;
  while (i < raw.length) {
    const ch = raw[i];
    if (ch === "\"") {
      const rest = raw.slice(i + 1).trim();
      if (rest.length > 0) {
        throw new YamlParseError(`Unexpected trailing characters after double-quoted string: ${rest}`, lineNumber);
      }
      return out;
    }
    if (ch === "\\") {
      i += 1;
      if (i >= raw.length) {
        throw new YamlParseError("Unterminated escape in double-quoted string", lineNumber);
      }
      const esc = raw[i];
      switch (esc) {
        case "\"": out += "\""; break;
        case "\\": out += "\\"; break;
        case "/": out += "/"; break;
        case "b": out += "\b"; break;
        case "f": out += "\f"; break;
        case "n": out += "\n"; break;
        case "r": out += "\r"; break;
        case "t": out += "\t"; break;
        case "0": out += "\0"; break;
        case " ": out += " "; break;
        case "x": {
          const hex = raw.slice(i + 1, i + 3);
          if (!/^[0-9a-fA-F]{2}$/.test(hex)) {
            throw new YamlParseError(`Invalid \\x escape: ${hex}`, lineNumber);
          }
          out += String.fromCharCode(Number.parseInt(hex, 16));
          i += 2;
          break;
        }
        case "u": {
          const hex = raw.slice(i + 1, i + 5);
          if (!/^[0-9a-fA-F]{4}$/.test(hex)) {
            throw new YamlParseError(`Invalid \\u escape: ${hex}`, lineNumber);
          }
          out += String.fromCharCode(Number.parseInt(hex, 16));
          i += 4;
          break;
        }
        default:
          throw new YamlParseError(`Unsupported escape sequence \\${esc}`, lineNumber);
      }
      i += 1;
    } else {
      out += ch;
      i += 1;
    }
  }
  throw new YamlParseError("Unterminated double-quoted string", lineNumber);
};

const parseSingleQuoted = (raw, lineNumber) => {
  let out = "";
  let i = 1;
  while (i < raw.length) {
    const ch = raw[i];
    if (ch === "'") {
      if (raw[i + 1] === "'") {
        out += "'";
        i += 2;
        continue;
      }
      const rest = raw.slice(i + 1).trim();
      if (rest.length > 0) {
        throw new YamlParseError(`Unexpected trailing characters after single-quoted string: ${rest}`, lineNumber);
      }
      return out;
    }
    out += ch;
    i += 1;
  }
  throw new YamlParseError("Unterminated single-quoted string", lineNumber);
};

const parseUnquotedScalar = (text, lineNumber) => {
  if (text === "" || text === "null" || text === "Null" || text === "NULL" || text === "~") {
    return null;
  }
  if (text === "true" || text === "True" || text === "TRUE") {
    return true;
  }
  if (text === "false" || text === "False" || text === "FALSE") {
    return false;
  }
  if (/^-?(?:0|[1-9][0-9]*)$/.test(text)) {
    const num = Number(text);
    if (Number.isSafeInteger(num)) {
      return num;
    }
  }
  if (/^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$/.test(text)) {
    const num = Number(text);
    if (Number.isFinite(num)) {
      return num;
    }
  }
  if (text.startsWith("!") && text.length > 1) {
    throw new YamlParseError(`Unsupported YAML tag "${text}"`, lineNumber);
  }
  return text;
};

const parseFlowValue = (input, startIdx, lineNumber, anchors) => {
  const skipWs = (idx) => {
    while (idx < input.length && (input[idx] === " " || input[idx] === "\t" || input[idx] === "\n")) {
      idx += 1;
    }
    return idx;
  };

  const parseFlowQuoted = (idx, quoteChar) => {
    let end = idx + 1;
    let escaped = false;
    while (end < input.length) {
      const ch = input[end];
      if (quoteChar === "\"") {
        if (escaped) {
          escaped = false;
        } else if (ch === "\\") {
          escaped = true;
        } else if (ch === "\"") {
          return { value: parseDoubleQuoted(input.slice(idx, end + 1), lineNumber), nextIdx: end + 1 };
        }
      } else if (ch === "'") {
        if (input[end + 1] === "'") {
          end += 1;
        } else {
          return { value: parseSingleQuoted(input.slice(idx, end + 1), lineNumber), nextIdx: end + 1 };
        }
      }
      end += 1;
    }
    throw new YamlParseError(`Unterminated ${quoteChar === "\"" ? "double" : "single"}-quoted string in flow collection`, lineNumber);
  };

  const parseNode = (idx) => {
    idx = skipWs(idx);
    if (idx >= input.length) {
      throw new YamlParseError("Unexpected end of flow collection", lineNumber);
    }
    const ch = input[idx];
    if (ch === "[") {
      idx += 1;
      const arr = [];
      idx = skipWs(idx);
      if (input[idx] === "]") {
        return { value: arr, nextIdx: idx + 1 };
      }
      while (idx < input.length) {
        const item = parseNode(idx);
        arr.push(item.value);
        idx = skipWs(item.nextIdx);
        if (input[idx] === ",") {
          idx += 1;
          idx = skipWs(idx);
          if (input[idx] === "]") {
            return { value: arr, nextIdx: idx + 1 };
          }
          continue;
        }
        if (input[idx] === "]") {
          return { value: arr, nextIdx: idx + 1 };
        }
        throw new YamlParseError(`Expected ',' or ']' in flow sequence, got '${input[idx] ?? "EOF"}'`, lineNumber);
      }
      throw new YamlParseError("Unterminated flow sequence '['", lineNumber);
    }

    if (ch === "{") {
      idx += 1;
      const obj = {};
      idx = skipWs(idx);
      if (input[idx] === "}") {
        return { value: obj, nextIdx: idx + 1 };
      }
      while (idx < input.length) {
        idx = skipWs(idx);
        let key;
        if (input[idx] === "\"" || input[idx] === "'") {
          const q = parseFlowQuoted(idx, input[idx]);
          key = String(q.value);
          idx = skipWs(q.nextIdx);
        } else {
          let keyEnd = idx;
          while (keyEnd < input.length && input[keyEnd] !== ":" && input[keyEnd] !== "}" && input[keyEnd] !== ",") {
            keyEnd += 1;
          }
          key = input.slice(idx, keyEnd).trim();
          if (!key) {
            throw new YamlParseError("Empty key in flow mapping", lineNumber);
          }
          idx = skipWs(keyEnd);
        }
        if (input[idx] !== ":") {
          throw new YamlParseError(`Expected ':' after key "${key}" in flow mapping`, lineNumber);
        }
        idx += 1;
        const val = parseNode(idx);
        if (Object.hasOwn(obj, key)) {
          throw new YamlParseError(`Duplicate key "${key}" in flow mapping`, lineNumber);
        }
        setOwnProperty(obj, key, val.value);
        idx = skipWs(val.nextIdx);
        if (input[idx] === ",") {
          idx += 1;
          idx = skipWs(idx);
          if (input[idx] === "}") {
            return { value: obj, nextIdx: idx + 1 };
          }
          continue;
        }
        if (input[idx] === "}") {
          return { value: obj, nextIdx: idx + 1 };
        }
        throw new YamlParseError(`Expected ',' or '}' in flow mapping, got '${input[idx] ?? "EOF"}'`, lineNumber);
      }
      throw new YamlParseError("Unterminated flow mapping '{'", lineNumber);
    }

    if (ch === "\"" || ch === "'") {
      return parseFlowQuoted(idx, ch);
    }

    if (ch === "*") {
      let end = idx + 1;
      while (end < input.length && !/[\s,\]}]/.test(input[end])) {
        end += 1;
      }
      const aliasName = input.slice(idx + 1, end);
      if (!anchors.has(aliasName)) {
        throw new YamlParseError(`Unknown YAML alias '*${aliasName}'`, lineNumber);
      }
      return { value: structuredClone(anchors.get(aliasName)), nextIdx: end };
    }

    let end = idx;
    while (end < input.length && input[end] !== "," && input[end] !== "]" && input[end] !== "}") {
      end += 1;
    }
    const token = input.slice(idx, end).trim();
    if (!token) {
      throw new YamlParseError("Empty scalar in flow collection", lineNumber);
    }
    return { value: parseUnquotedScalar(token, lineNumber), nextIdx: end };
  };

  return parseNode(startIdx);
};

const findMappingColon = (trimmed) => {
  let inSingle = false;
  let inDouble = false;
  let escaped = false;
  let flowDepth = 0;
  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed[i];
    if (inDouble) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === "\"") {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      if (ch === "'") {
        if (trimmed[i + 1] === "'") {
          i += 1;
        } else {
          inSingle = false;
        }
      }
      continue;
    }
    if (ch === "\"") {
      inDouble = true;
    } else if (ch === "'") {
      inSingle = true;
    } else if (ch === "[" || ch === "{") {
      flowDepth += 1;
    } else if (ch === "]" || ch === "}") {
      flowDepth = Math.max(0, flowDepth - 1);
    } else if (flowDepth === 0 && ch === ":") {
      const next = trimmed[i + 1];
      if (next === undefined || next === " " || next === "\t") {
        return i;
      }
    }
  }
  return -1;
};

const parseMappingKey = (rawKey, lineNumber) => {
  const trimmed = rawKey.trim();
  if (!trimmed) {
    throw new YamlParseError("Empty mapping key", lineNumber);
  }
  if (trimmed.startsWith("\"")) {
    return parseDoubleQuoted(trimmed, lineNumber);
  }
  if (trimmed.startsWith("'")) {
    return parseSingleQuoted(trimmed, lineNumber);
  }
  return trimmed;
};

const extractAnchor = (valueText, lineNumber) => {
  if (!valueText.startsWith("&")) {
    return { anchorName: null, rest: valueText };
  }
  let end = 1;
  while (end < valueText.length && !isWhitespace(valueText[end])) {
    end += 1;
  }
  const anchorName = valueText.slice(1, end);
  if (!anchorName) {
    throw new YamlParseError("Invalid empty anchor '&'", lineNumber);
  }
  return { anchorName, rest: valueText.slice(end).trimStart() };
};

export function parseYaml(yamlText) {
  if (typeof yamlText !== "string") {
    throw new YamlParseError("YAML input must be a string");
  }

  const normalized = yamlText.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const rawLines = normalized.split("\n");
  const lines = [];
  let sawDocEnd = false;

  for (let idx = 0; idx < rawLines.length; idx += 1) {
    const raw = rawLines[idx];
    const lineNumber = idx + 1;
    const leadingTabsMatch = raw.match(/^( *)\t/);
    if (leadingTabsMatch) {
      throw new YamlParseError("Tab characters are not allowed in YAML indentation", lineNumber);
    }
    const indentMatch = raw.match(/^( *)/);
    const indent = indentMatch[1].length;
    const stripped = stripInlineComment(raw);
    const trimmed = stripped.slice(indent);
    if (trimmed === "") {
      lines.push({ lineNumber, indent, raw, trimmed: "", isBlank: true });
      continue;
    }
    if (indent === 0 && trimmed === "---") {
      if (lines.some((l) => !l.isBlank)) {
        throw new YamlParseError("Multiple YAML documents are not supported", lineNumber);
      }
      continue;
    }
    if (indent === 0 && trimmed === "...") {
      sawDocEnd = true;
      continue;
    }
    if (sawDocEnd) {
      throw new YamlParseError("Unexpected content after '...' document terminator", lineNumber);
    }
    lines.push({ lineNumber, indent, raw, trimmed, isBlank: false });
  }

  const anchors = new Map();
  let pos = 0;

  const skipBlanks = () => {
    while (pos < lines.length && lines[pos].isBlank) {
      pos += 1;
    }
  };

  const countFlowBalance = (text) => {
    let square = 0;
    let curly = 0;
    let inSingle = false;
    let inDouble = false;
    let escaped = false;
    for (let i = 0; i < text.length; i += 1) {
      const ch = text[i];
      if (inDouble) {
        if (escaped) escaped = false;
        else if (ch === "\\") escaped = true;
        else if (ch === "\"") inDouble = false;
        continue;
      }
      if (inSingle) {
        if (ch === "'") {
          if (text[i + 1] === "'") i += 1;
          else inSingle = false;
        }
        continue;
      }
      if (ch === "\"") inDouble = true;
      else if (ch === "'") inSingle = true;
      else if (ch === "[") square += 1;
      else if (ch === "]") square -= 1;
      else if (ch === "{") curly += 1;
      else if (ch === "}") curly -= 1;
    }
    return { square, curly };
  };

  const readMultiLineFlow = (firstText, startLineNumber) => {
    let combined = firstText;
    let balance = countFlowBalance(combined);
    while (balance.square > 0 || balance.curly > 0) {
      pos += 1;
      if (pos >= lines.length) {
        throw new YamlParseError("Unterminated multi-line flow collection", startLineNumber);
      }
      if (lines[pos].isBlank) {
        continue;
      }
      combined += `\n${lines[pos].trimmed}`;
      balance = countFlowBalance(combined);
    }
    const parsed = parseFlowValue(combined, 0, startLineNumber, anchors);
    const trailing = combined.slice(parsed.nextIdx).trim();
    if (trailing.length > 0) {
      throw new YamlParseError(`Unexpected trailing content in flow value: ${trailing}`, startLineNumber);
    }
    pos += 1;
    return parsed.value;
  };

  const readBlockScalar = (header, parentIndent, startLineNumber) => {
    const style = header[0]; // '|' or '>'
    const modifiers = header.slice(1).trim();
    let chomp = "clip";
    let explicitIndent = null;
    for (const ch of modifiers) {
      if (ch === "-") chomp = "strip";
      else if (ch === "+") chomp = "keep";
      else if (ch >= "1" && ch <= "9") explicitIndent = Number(ch);
      else throw new YamlParseError(`Invalid block scalar header modifier '${ch}'`, startLineNumber);
    }

    pos += 1;
    const rawScalarLines = [];
    let blockIndent = explicitIndent !== null ? parentIndent + explicitIndent : null;

    while (pos < lines.length) {
      const line = lines[pos];
      if (line.raw.trim() === "") {
        rawScalarLines.push("");
        pos += 1;
        continue;
      }
      const lineIndent = line.raw.match(/^( *)/)[1].length;
      if (blockIndent === null) {
        if (lineIndent <= parentIndent) {
          break;
        }
        blockIndent = lineIndent;
      } else if (lineIndent < blockIndent) {
        break;
      }
      rawScalarLines.push(line.raw.slice(blockIndent));
      pos += 1;
    }

    if (rawScalarLines.length === 0) {
      return "";
    }

    // Trim trailing empty lines according to chomping behavior
    let trailingEmptyCount = 0;
    for (let i = rawScalarLines.length - 1; i >= 0 && rawScalarLines[i] === ""; i -= 1) {
      trailingEmptyCount += 1;
    }
    const bodyLines = rawScalarLines.slice(0, rawScalarLines.length - trailingEmptyCount);
    if (bodyLines.length === 0) {
      return chomp === "keep" ? "\n".repeat(trailingEmptyCount) : "";
    }

    let joined;
    if (style === "|") {
      joined = bodyLines.join("\n");
    } else {
      // Folded scalar '>'
      const parts = [];
      let sawNonEmpty = false;
      let prevNonEmptyIndented = false;
      for (let i = 0; i < bodyLines.length; i += 1) {
        const cur = bodyLines[i];
        if (i === 0) {
          if (cur === "") {
            parts.push("\n");
          } else {
            parts.push(cur);
            sawNonEmpty = true;
            prevNonEmptyIndented = cur.startsWith(" ");
          }
          continue;
        }
        const prev = bodyLines[i - 1];
        if (cur === "") {
          parts.push("\n");
        } else if (prev === "") {
          if (sawNonEmpty && (cur.startsWith(" ") || prevNonEmptyIndented)) {
            parts.push(`\n${cur}`);
          } else {
            parts.push(cur);
          }
          sawNonEmpty = true;
          prevNonEmptyIndented = cur.startsWith(" ");
        } else {
          if (cur.startsWith(" ") || prev.startsWith(" ")) {
            parts.push(`\n${cur}`);
          } else {
            parts.push(` ${cur}`);
          }
          sawNonEmpty = true;
          prevNonEmptyIndented = cur.startsWith(" ");
        }
      }
      joined = parts.join("");
    }

    if (chomp === "strip") {
      return joined;
    }
    if (chomp === "keep") {
      return `${joined}\n${"\n".repeat(trailingEmptyCount)}`;
    }
    return `${joined}\n`;
  };

  const parseInlineValue = (valueText, parentIndent, lineNumber) => {
    const { anchorName, rest } = extractAnchor(valueText, lineNumber);
    let parsedValue;

    if (rest === "" || rest === null) {
      pos += 1;
      parsedValue = null;
    } else if (rest.startsWith("|") || rest.startsWith(">")) {
      parsedValue = readBlockScalar(rest, parentIndent, lineNumber);
    } else if (rest.startsWith("[") || rest.startsWith("{")) {
      parsedValue = readMultiLineFlow(rest, lineNumber);
    } else if (rest.startsWith("\"")) {
      parsedValue = parseDoubleQuoted(rest, lineNumber);
      pos += 1;
    } else if (rest.startsWith("'")) {
      parsedValue = parseSingleQuoted(rest, lineNumber);
      pos += 1;
    } else if (rest.startsWith("*")) {
      const aliasName = rest.slice(1).trim();
      if (!anchors.has(aliasName)) {
        throw new YamlParseError(`Unknown YAML alias '*${aliasName}'`, lineNumber);
      }
      parsedValue = structuredClone(anchors.get(aliasName));
      pos += 1;
    } else {
      parsedValue = parseUnquotedScalar(rest, lineNumber);
      pos += 1;
    }

    if (anchorName) {
      anchors.set(anchorName, structuredClone(parsedValue));
    }
    return parsedValue;
  };

  const isSequenceLine = (line) => line.trimmed === "-" || line.trimmed.startsWith("- ");

  const parseBlock = (minIndent) => {
    skipBlanks();
    if (pos >= lines.length) {
      return null;
    }
    const first = lines[pos];
    if (first.indent < minIndent) {
      return null;
    }
    if (isSequenceLine(first)) {
      return parseSequence(first.indent);
    }
    if (first.trimmed.startsWith("[") || first.trimmed.startsWith("{")) {
      return readMultiLineFlow(first.trimmed, first.lineNumber);
    }
    const colonIdx = findMappingColon(first.trimmed);
    if (colonIdx !== -1) {
      return parseMapping(first.indent);
    }
    return parseInlineValue(first.trimmed, first.indent, first.lineNumber);
  };

  const parseSequence = (seqIndent) => {
    const result = [];
    while (true) {
      skipBlanks();
      if (pos >= lines.length) {
        break;
      }
      const line = lines[pos];
      if (line.indent < seqIndent) {
        break;
      }
      if (line.indent > seqIndent) {
        throw new YamlParseError(`Unexpected indentation ${line.indent} inside sequence at indent ${seqIndent}`, line.lineNumber);
      }
      if (!isSequenceLine(line)) {
        break;
      }

      const afterDash = line.trimmed.length === 1 ? "" : line.trimmed.slice(2).trimStart();
      if (afterDash === "") {
        pos += 1;
        skipBlanks();
        if (pos < lines.length && lines[pos].indent > seqIndent) {
          result.push(parseBlock(seqIndent + 1));
        } else {
          result.push(null);
        }
        continue;
      }

      const { anchorName, rest } = extractAnchor(afterDash, line.lineNumber);
      if (rest === "" && anchorName) {
        pos += 1;
        skipBlanks();
        const nested = pos < lines.length && lines[pos].indent > seqIndent ? parseBlock(seqIndent + 1) : null;
        anchors.set(anchorName, structuredClone(nested));
        result.push(nested);
        continue;
      }

      if (rest === "-" || rest.startsWith("- ")) {
        // Nested sequence starting on same line: `- - item`
        const nestedIndent = line.indent + (line.trimmed.length - afterDash.length);
        lines[pos] = { ...line, indent: nestedIndent, trimmed: rest };
        const nestedSeq = parseSequence(nestedIndent);
        if (anchorName) anchors.set(anchorName, structuredClone(nestedSeq));
        result.push(nestedSeq);
        continue;
      }

      const colonIdx = findMappingColon(rest);
      if (colonIdx !== -1) {
        // Inline mapping starting after '- '
        const itemIndent = line.indent + (line.trimmed.length - rest.length);
        lines[pos] = { ...line, indent: itemIndent, trimmed: rest };
        const nestedMap = parseMapping(itemIndent);
        if (anchorName) anchors.set(anchorName, structuredClone(nestedMap));
        result.push(nestedMap);
        continue;
      }

      const val = parseInlineValue(afterDash, seqIndent, line.lineNumber);
      result.push(val);
    }
    return result;
  };

  const parseMapping = (mapIndent) => {
    const obj = {};
    const mergeQueue = [];
    while (true) {
      skipBlanks();
      if (pos >= lines.length) {
        break;
      }
      const line = lines[pos];
      if (line.indent < mapIndent) {
        break;
      }
      if (line.indent > mapIndent) {
        throw new YamlParseError(`Unexpected indentation ${line.indent} inside mapping at indent ${mapIndent}`, line.lineNumber);
      }
      if (isSequenceLine(line)) {
        break;
      }
      const colonIdx = findMappingColon(line.trimmed);
      if (colonIdx === -1) {
        throw new YamlParseError(`Expected mapping 'key: value', got: ${line.trimmed}`, line.lineNumber);
      }
      const rawKey = line.trimmed.slice(0, colonIdx);
      const key = parseMappingKey(rawKey, line.lineNumber);
      const afterColon = line.trimmed.slice(colonIdx + 1).trimStart();

      let value;
      if (afterColon === "") {
        pos += 1;
        skipBlanks();
        if (pos < lines.length) {
          const next = lines[pos];
          if (next.indent > mapIndent) {
            value = parseBlock(mapIndent + 1);
          } else if (next.indent === mapIndent && isSequenceLine(next)) {
            value = parseSequence(mapIndent);
          } else {
            value = null;
          }
        } else {
          value = null;
        }
      } else if (afterColon.startsWith("&")) {
        const { anchorName, rest } = extractAnchor(afterColon, line.lineNumber);
        if (rest === "") {
          pos += 1;
          skipBlanks();
          if (pos < lines.length && (lines[pos].indent > mapIndent || (lines[pos].indent === mapIndent && isSequenceLine(lines[pos])))) {
            value = parseBlock(mapIndent);
          } else {
            value = null;
          }
          anchors.set(anchorName, structuredClone(value));
        } else {
          value = parseInlineValue(afterColon, mapIndent, line.lineNumber);
        }
      } else {
        value = parseInlineValue(afterColon, mapIndent, line.lineNumber);
      }

      if (key === "<<") {
        const mergeSources = Array.isArray(value) ? value : [value];
        for (const src of mergeSources) {
          if (!src || typeof src !== "object" || Array.isArray(src)) {
            throw new YamlParseError("YAML merge key '<<' target must be a mapping", line.lineNumber);
          }
          mergeQueue.push(src);
        }
      } else {
        if (Object.hasOwn(obj, key)) {
          throw new YamlParseError(`Duplicate key "${key}" in mapping`, line.lineNumber);
        }
        setOwnProperty(obj, key, value);
      }
    }
    for (const src of mergeQueue) {
      for (const [mKey, mVal] of Object.entries(src)) {
        if (!Object.hasOwn(obj, mKey)) {
          setOwnProperty(obj, mKey, structuredClone(mVal));
        }
      }
    }
    return obj;
  };

  skipBlanks();
  if (pos >= lines.length) {
    return null;
  }
  const root = parseBlock(0);
  skipBlanks();
  if (pos < lines.length) {
    throw new YamlParseError(`Unexpected trailing content: ${lines[pos].trimmed}`, lines[pos].lineNumber);
  }
  return root;
}

export function serializeCanonicalJson(value) {
  return `${JSON.stringify(value, null, 2)}\n`;
}
