import ts from "typescript";

/**
 * The parameter of the signature the checker resolves for `call` that each of its arguments is bound to: none where
 * the signature states no such name (a binding pattern, a call of `any`), and from a spread on unless the rest
 * parameter takes it and all that follow.
 */
export function parametersOf(
  checker: ts.TypeChecker,
  call: ts.CallExpression | ts.NewExpression,
): (string | undefined)[] {
  const args = call.arguments ?? [];
  const signature = args.length > 0 ? checker.getResolvedSignature(call) : undefined;
  if (signature === undefined) return [];
  const declared = signature.getParameters().map((symbol) => symbol.valueDeclaration);
  const names = declared.map((node) =>
    node !== undefined && ts.isParameter(node) && ts.isIdentifier(node.name) ? node.name.text : undefined,
  );
  const last = declared.at(-1);
  const rest = last !== undefined && ts.isParameter(last) && last.dotDotDotToken !== undefined;
  const restAt = rest ? declared.length - 1 : Number.POSITIVE_INFINITY;
  const spread = args.findIndex(ts.isSpreadElement);
  const unknownFrom = spread === -1 || spread >= restAt ? Number.POSITIVE_INFINITY : spread;
  return args.map((_, at) => (at >= unknownFrom ? undefined : names[Math.min(at, restAt)]));
}
