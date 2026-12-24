export const CONNECTORS = {
  space: " ",
  newline: "\n",
  comma: "，",
  period: "。",
  semicolon: "；",
  caesura: "、",
} as const;

export type ConnectorId = keyof typeof CONNECTORS;
export const DEFAULT_CONNECTOR: ConnectorId = "newline";
