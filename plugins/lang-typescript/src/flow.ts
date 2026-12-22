import ts from "typescript";
import type { Flow as FlowEvent } from "./sdk/wire.ts";

/** What the walk asks of the program: whether a call calls the measured function, and what a name stands for. */
export interface Program {
  calls(call: ts.CallExpression): boolean;
  /** The target of a callee or a thrown value, spelled as a reference's; undefined when it is no name. */
  target(expression: ts.Expression): string | undefined;
}

/** Walks one function body and normalizes its control flow. */
export class FlowWalker {
  readonly events: FlowEvent[] = [];
  deepest = 0;
  count = 0;
  private nesting = 0;

  constructor(private readonly program: Program) {}

  /** Measures a body: a block, or the expression of an arrow function. */
  run(body: ts.ConciseBody): void {
    if (ts.isBlock(body)) {
      this.walk(body);
    } else {
      this.count += 1;
      this.walk(body);
    }
  }

  private walk(node: ts.Node | undefined): void {
    if (node === undefined) return;
    if (ts.isBlock(node)) {
      this.count += statementCount(node.statements);
      ts.forEachChild(node, (child) => this.walk(child));
    } else if (ts.isIfStatement(node)) {
      this.ifStatement(node, false);
    } else if (isLoop(node)) {
      this.loop(node);
    } else if (ts.isSwitchStatement(node)) {
      this.switchStatement(node);
    } else if (ts.isTryStatement(node)) {
      this.tryStatement(node);
    } else if (ts.isConditionalExpression(node)) {
      this.conditional(node);
    } else if (isFunctionLike(node)) {
      this.nested(() => this.functionBody(node));
    } else if (ts.isBinaryExpression(node) && isLogical(node.operatorToken.kind)) {
      this.logic(node);
    } else if (isLabeledJump(node)) {
      this.event("jump");
    } else {
      if (ts.isCallExpression(node) && this.program.calls(node)) this.event("recursion");
      ts.forEachChild(node, (child) => this.walk(child));
    }
  }

  private functionBody(node: ts.Node): void {
    const body = (node as ts.FunctionLikeDeclaration).body;
    if (body === undefined) return;
    if (!ts.isBlock(body)) this.count += 1;
    this.walk(body);
  }

  private ifStatement(node: ts.IfStatement, chained: boolean): void {
    this.branch(
      chained ? "else-if" : "if",
      node.expression,
      node.elseStatement === undefined ? node.thenStatement : undefined,
    );
    this.walk(node.expression);
    this.nested(() => this.walk(node.thenStatement));
    const other = node.elseStatement;
    if (other === undefined) return;
    if (ts.isIfStatement(other)) {
      this.ifStatement(other, true);
    } else {
      this.event("else");
      this.nested(() => this.walk(other));
    }
  }

  private loop(node: ts.IterationStatement): void {
    this.event("loop");
    ts.forEachChild(node, (child) => {
      if (child !== node.statement) this.walk(child);
    });
    this.nested(() => this.walk(node.statement));
  }

  private switchStatement(node: ts.SwitchStatement): void {
    const clauses = node.caseBlock.clauses;
    const arms = clauses.filter((clause) => ts.isCaseClause(clause)).length;
    const returning =
      clauses.length > 0 &&
      clauses.every((clause) => clause.statements.length === 1 && ts.isReturnStatement(clause.statements[0]!));
    this.events.push({ ...this.at("switch"), arms, ...(returning ? { returning } : {}) });
    this.walk(node.expression);
    this.nested(() => {
      for (const clause of clauses) {
        this.count += 1;
        if (ts.isCaseClause(clause)) this.walk(clause.expression);
        this.count += statementCount(clause.statements);
        for (const statement of clause.statements) this.walk(statement);
      }
    });
  }

  private tryStatement(node: ts.TryStatement): void {
    this.walk(node.tryBlock);
    const handler = node.catchClause;
    if (handler !== undefined) {
      this.event("catch");
      this.walk(handler.variableDeclaration);
      this.nested(() => this.walk(handler.block));
    }
    this.walk(node.finallyBlock);
  }

  private conditional(node: ts.ConditionalExpression): void {
    this.branch("if", node.condition);
    this.walk(node.condition);
    this.nested(() => {
      this.walk(node.whenTrue);
      this.walk(node.whenFalse);
    });
  }

  /** One event per run of like operators in a chain of `&&`, `||` and `??`, looking through parentheses. */
  private logic(node: ts.BinaryExpression): void {
    const operators: ts.SyntaxKind[] = [];
    const leaves: ts.Expression[] = [];
    chain(node, operators, leaves);
    for (let i = 0; i < operators.length;) {
      let j = i;
      while (j < operators.length && operators[j] === operators[i]) j++;
      this.events.push({ ...this.at("logic"), operators: j - i });
      i = j;
    }
    for (const leaf of leaves) this.walk(leaf);
  }

  private nested(run: () => void): void {
    this.nesting++;
    this.deepest = Math.max(this.deepest, this.nesting);
    run();
    this.nesting--;
  }

  /** An `if`, with what its one statement does when it has no `else`. */
  private branch(kind: "if" | "else-if", condition: ts.Expression, only?: ts.Statement): void {
    const event = this.at(kind);
    if (!comparing(condition)) event.condition = "value";
    if (only !== undefined) Object.assign(event, this.then(only));
    this.events.push(event);
  }

  /** The one statement of a branch, and what a call or a throw of it names. */
  private then(statement: ts.Statement): Pick<FlowEvent, "then" | "to"> {
    const one = ts.isBlock(statement)
      ? statement.statements.length === 1
        ? statement.statements[0]
        : undefined
      : statement;
    if (one === undefined) return {};
    if (ts.isReturnStatement(one)) return { then: "return" };
    if (ts.isBreakStatement(one)) return { then: "break" };
    if (ts.isContinueStatement(one)) return { then: "continue" };
    if (ts.isThrowStatement(one)) return this.named("throw", one.expression);
    if (!ts.isExpressionStatement(one)) return {};
    let expression = one.expression;
    while (ts.isParenthesizedExpression(expression) || ts.isAwaitExpression(expression))
      expression = expression.expression;
    return ts.isCallExpression(expression) ? this.named("call", expression) : {};
  }

  private named(then: "throw" | "call", value: ts.Expression): Pick<FlowEvent, "then" | "to"> {
    const of = ts.isCallExpression(value) || ts.isNewExpression(value) ? value.expression : value;
    const to = this.program.target(of);
    return to === undefined ? { then } : { then, to };
  }

  private at(kind: FlowEvent["kind"]): FlowEvent {
    return this.nesting === 0 ? { kind } : { kind, nesting: this.nesting };
  }

  private event(kind: FlowEvent["kind"]): void {
    this.events.push(this.at(kind));
  }
}

/** A node whose body is a function of its own: a closure raises the nesting of what it contains. */
export function isFunctionLike(node: ts.Node): boolean {
  return (
    ts.isFunctionExpression(node) ||
    ts.isArrowFunction(node) ||
    ts.isFunctionDeclaration(node) ||
    ts.isMethodDeclaration(node) ||
    ts.isConstructorDeclaration(node) ||
    ts.isGetAccessorDeclaration(node) ||
    ts.isSetAccessorDeclaration(node)
  );
}

/** The statements of a list, empty ones excluded. */
export function statementCount(list: readonly ts.Statement[]): number {
  return list.filter((statement) => !ts.isEmptyStatement(statement)).length;
}

/** The leaf tokens of a node, comments excluded. */
export function countTokens(node: ts.Node, file: ts.SourceFile): number {
  if (node.kind >= ts.SyntaxKind.FirstJSDocNode && node.kind <= ts.SyntaxKind.LastJSDocNode) return 0;
  if (node.kind === ts.SyntaxKind.EndOfFileToken || node.end === node.pos) return 0;
  const children = node.getChildren(file);
  if (children.length === 0) return 1;
  let total = 0;
  for (const child of children) total += countTokens(child, file);
  return total;
}

function chain(node: ts.Expression, operators: ts.SyntaxKind[], leaves: ts.Expression[]): void {
  let current = node;
  while (ts.isParenthesizedExpression(current)) current = current.expression;
  if (!ts.isBinaryExpression(current) || !isLogical(current.operatorToken.kind)) {
    leaves.push(current);
    return;
  }
  chain(current.left, operators, leaves);
  operators.push(current.operatorToken.kind);
  chain(current.right, operators, leaves);
}

function isLogical(kind: ts.SyntaxKind): boolean {
  return (
    kind === ts.SyntaxKind.AmpersandAmpersandToken ||
    kind === ts.SyntaxKind.BarBarToken ||
    kind === ts.SyntaxKind.QuestionQuestionToken
  );
}

function isLoop(node: ts.Node): node is ts.IterationStatement {
  return (
    ts.isForStatement(node) ||
    ts.isForInStatement(node) ||
    ts.isForOfStatement(node) ||
    ts.isWhileStatement(node) ||
    ts.isDoStatement(node)
  );
}

function isLabeledJump(node: ts.Node): boolean {
  return (ts.isBreakStatement(node) || ts.isContinueStatement(node)) && node.label !== undefined;
}

/** A comparison, a negation, or `&&` and `||` of those only. */
function comparing(expression: ts.Expression): boolean {
  if (ts.isParenthesizedExpression(expression)) return comparing(expression.expression);
  if (ts.isPrefixUnaryExpression(expression)) return expression.operator === ts.SyntaxKind.ExclamationToken;
  if (!ts.isBinaryExpression(expression)) return false;
  const operator = expression.operatorToken.kind;
  if (operator === ts.SyntaxKind.AmpersandAmpersandToken || operator === ts.SyntaxKind.BarBarToken) {
    return comparing(expression.left) && comparing(expression.right);
  }
  return COMPARISONS.has(operator);
}

const COMPARISONS = new Set<ts.SyntaxKind>([
  ts.SyntaxKind.EqualsEqualsToken,
  ts.SyntaxKind.EqualsEqualsEqualsToken,
  ts.SyntaxKind.ExclamationEqualsToken,
  ts.SyntaxKind.ExclamationEqualsEqualsToken,
  ts.SyntaxKind.LessThanToken,
  ts.SyntaxKind.GreaterThanToken,
  ts.SyntaxKind.LessThanEqualsToken,
  ts.SyntaxKind.GreaterThanEqualsToken,
]);
