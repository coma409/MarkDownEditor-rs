//! 一元函数表达式的解析与求值：给 `line (t, 0.5*t*t) samples 41` 这类写法用。
//!
//! 只用标准库手写递归下降，支持：
//! - 变量 `t`（也接受 `x`）、常数 `pi` `e`
//! - 运算 `+ - * / ^`、括号、一元负号
//! - 函数 `sin cos tan asin acos atan sqrt abs exp ln log log2 floor ceil round`
//!
//! 目标不是通用计算器，而是「能画数学函数曲线」：表达式在一次解析后编译成 AST，
//! 采样时反复求值，不必再碰字符串。

/// 编译后的表达式。
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    /// 逆波兰序列：求值时用一个数值栈走一遍，比递归走 AST 快且好写
    ops: Vec<Op>,
}

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Number(f64),
    Variable,
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Neg,
    Call(Func),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Func {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sqrt,
    Abs,
    Exp,
    Ln,
    Log10,
    Log2,
    Floor,
    Ceil,
    Round,
}

impl Func {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "sin" => Self::Sin,
            "cos" => Self::Cos,
            "tan" => Self::Tan,
            "asin" => Self::Asin,
            "acos" => Self::Acos,
            "atan" => Self::Atan,
            "sqrt" => Self::Sqrt,
            "abs" => Self::Abs,
            "exp" => Self::Exp,
            "ln" => Self::Ln,
            "log" | "log10" | "lg" => Self::Log10,
            "log2" => Self::Log2,
            "floor" => Self::Floor,
            "ceil" => Self::Ceil,
            "round" => Self::Round,
            _ => return None,
        })
    }

    fn apply(self, value: f64) -> f64 {
        match self {
            Self::Sin => value.sin(),
            Self::Cos => value.cos(),
            Self::Tan => value.tan(),
            Self::Asin => value.asin(),
            Self::Acos => value.acos(),
            Self::Atan => value.atan(),
            Self::Sqrt => value.sqrt(),
            Self::Abs => value.abs(),
            Self::Exp => value.exp(),
            Self::Ln => value.ln(),
            Self::Log10 => value.log10(),
            Self::Log2 => value.log2(),
            Self::Floor => value.floor(),
            Self::Ceil => value.ceil(),
            Self::Round => value.round(),
        }
    }
}

impl Expr {
    /// 解析表达式文本。
    pub fn parse(text: &str) -> Result<Self, String> {
        let tokens = tokenize(text)?;
        if tokens.is_empty() {
            return Err("表达式是空的".to_string());
        }
        let mut parser = Parser {
            tokens,
            position: 0,
        };
        let mut ops = Vec::new();
        parser.expression(&mut ops)?;
        if parser.position < parser.tokens.len() {
            return Err(format!(
                "表达式在第 {} 个记号处有多余内容：{}",
                parser.position + 1,
                text
            ));
        }
        Ok(Self { ops })
    }

    /// 代入变量值求值。
    pub fn eval(&self, variable: f64) -> f64 {
        let mut stack: Vec<f64> = Vec::with_capacity(self.ops.len());
        for op in &self.ops {
            match op {
                Op::Number(value) => stack.push(*value),
                Op::Variable => stack.push(variable),
                Op::Neg => {
                    if let Some(top) = stack.pop() {
                        stack.push(-top);
                    }
                }
                Op::Call(func) => {
                    if let Some(top) = stack.pop() {
                        stack.push(func.apply(top));
                    }
                }
                binary => {
                    let (Some(right), Some(left)) = (stack.pop(), stack.pop()) else {
                        return f64::NAN;
                    };
                    stack.push(match binary {
                        Op::Add => left + right,
                        Op::Sub => left - right,
                        Op::Mul => left * right,
                        Op::Div => left / right,
                        Op::Pow => left.powf(right),
                        _ => f64::NAN,
                    });
                }
            }
        }
        stack.pop().unwrap_or(f64::NAN)
    }

    /// 在 `[from, to]` 上等距采样 `count` 点（`count` 至少 2，最多 10 000）。
    pub fn sample(&self, from: f64, to: f64, count: usize) -> Vec<(f64, f64)> {
        let count = count.clamp(2, 10_000);
        let step = (to - from) / (count - 1) as f64;
        (0..count)
            .map(|index| {
                let x = from + step * index as f64;
                (x, self.eval(x))
            })
            .filter(|(_, y)| y.is_finite())
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Variable,
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            ch if ch.is_whitespace() => index += 1,
            '+' => {
                tokens.push(Token::Plus);
                index += 1;
            }
            '-' | '−' => {
                tokens.push(Token::Minus);
                index += 1;
            }
            '*' | '×' => {
                tokens.push(Token::Star);
                index += 1;
            }
            '/' | '÷' => {
                tokens.push(Token::Slash);
                index += 1;
            }
            '^' => {
                tokens.push(Token::Caret);
                index += 1;
            }
            '(' | '（' => {
                tokens.push(Token::Open);
                index += 1;
            }
            ')' | '）' => {
                tokens.push(Token::Close);
                index += 1;
            }
            ch if ch.is_ascii_digit() || ch == '.' => {
                let start = index;
                while index < chars.len()
                    && (chars[index].is_ascii_digit() || chars[index] == '.')
                {
                    index += 1;
                }
                // 指数写法（1e-3）
                if index < chars.len() && (chars[index] == 'e' || chars[index] == 'E') {
                    let mut probe = index + 1;
                    if probe < chars.len() && (chars[probe] == '+' || chars[probe] == '-') {
                        probe += 1;
                    }
                    if probe < chars.len() && chars[probe].is_ascii_digit() {
                        index = probe;
                        while index < chars.len() && chars[index].is_ascii_digit() {
                            index += 1;
                        }
                    }
                }
                let literal: String = chars[start..index].iter().collect();
                let value = literal
                    .parse::<f64>()
                    .map_err(|_| format!("无法解析数字：{literal}"))?;
                tokens.push(Token::Number(value));
            }
            ch if ch.is_alphabetic() || ch == '_' => {
                let start = index;
                while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_')
                {
                    index += 1;
                }
                let word: String = chars[start..index].iter().collect();
                match word.to_ascii_lowercase().as_str() {
                    "t" | "x" => tokens.push(Token::Variable),
                    "pi" => tokens.push(Token::Number(std::f64::consts::PI)),
                    "e" => tokens.push(Token::Number(std::f64::consts::E)),
                    _ => tokens.push(Token::Ident(word)),
                }
            }
            other => return Err(format!("表达式里有无法识别的字符：{other}")),
        }
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.peek() == Some(token) {
            self.position += 1;
            return true;
        }
        false
    }

    /// 加减
    fn expression(&mut self, ops: &mut Vec<Op>) -> Result<(), String> {
        self.term(ops)?;
        loop {
            if self.eat(&Token::Plus) {
                self.term(ops)?;
                ops.push(Op::Add);
            } else if self.eat(&Token::Minus) {
                self.term(ops)?;
                ops.push(Op::Sub);
            } else {
                return Ok(());
            }
        }
    }

    /// 乘除
    fn term(&mut self, ops: &mut Vec<Op>) -> Result<(), String> {
        self.unary(ops)?;
        loop {
            if self.eat(&Token::Star) {
                self.unary(ops)?;
                ops.push(Op::Mul);
            } else if self.eat(&Token::Slash) {
                self.unary(ops)?;
                ops.push(Op::Div);
            } else {
                return Ok(());
            }
        }
    }

    /// 一元负号（`-2^2` 按数学惯例等于 `-(2^2)`）
    fn unary(&mut self, ops: &mut Vec<Op>) -> Result<(), String> {
        if self.eat(&Token::Minus) {
            self.unary(ops)?;
            ops.push(Op::Neg);
            return Ok(());
        }
        if self.eat(&Token::Plus) {
            return self.unary(ops);
        }
        self.power(ops)
    }

    /// 乘方（右结合，指数允许一元负号：`2^-3`）
    fn power(&mut self, ops: &mut Vec<Op>) -> Result<(), String> {
        self.atom(ops)?;
        if self.eat(&Token::Caret) {
            self.unary(ops)?;
            ops.push(Op::Pow);
        }
        Ok(())
    }

    fn atom(&mut self, ops: &mut Vec<Op>) -> Result<(), String> {
        match self.peek().cloned() {
            Some(Token::Number(value)) => {
                self.position += 1;
                ops.push(Op::Number(value));
                Ok(())
            }
            Some(Token::Variable) => {
                self.position += 1;
                ops.push(Op::Variable);
                Ok(())
            }
            Some(Token::Ident(name)) => {
                self.position += 1;
                let func = Func::from_name(&name)
                    .ok_or_else(|| format!("未知函数或标识符：{name}"))?;
                if !self.eat(&Token::Open) {
                    return Err(format!("函数 {name} 后面缺少左括号"));
                }
                self.expression(ops)?;
                if !self.eat(&Token::Close) {
                    return Err(format!("函数 {name} 缺少右括号"));
                }
                ops.push(Op::Call(func));
                Ok(())
            }
            Some(Token::Open) => {
                self.position += 1;
                self.expression(ops)?;
                if !self.eat(&Token::Close) {
                    return Err("括号没有闭合".to_string());
                }
                Ok(())
            }
            Some(other) => Err(format!("表达式在此处不该出现 {other:?}")),
            None => Err("表达式意外结束".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str, variable: f64) -> f64 {
        Expr::parse(text).expect("表达式应能解析").eval(variable)
    }

    #[test]
    fn evaluates_arithmetic_with_precedence() {
        assert!((eval("1 + 2 * 3", 0.0) - 7.0).abs() < 1e-12);
        assert!((eval("(1 + 2) * 3", 0.0) - 9.0).abs() < 1e-12);
        assert!((eval("2 ^ 3 ^ 2", 0.0) - 512.0).abs() < 1e-9, "乘方应右结合");
        assert!((eval("-2 ^ 2", 0.0) + 4.0).abs() < 1e-9, "负号先于乘方作用在底数上");
    }

    #[test]
    fn evaluates_variable_and_functions() {
        assert!((eval("t", 3.5) - 3.5).abs() < 1e-12);
        assert!((eval("0.5*t*t", 4.0) - 8.0).abs() < 1e-12);
        assert!((eval("sin(pi/2)", 0.0) - 1.0).abs() < 1e-12);
        assert!((eval("sqrt(abs(-16))", 0.0) - 4.0).abs() < 1e-12);
        assert!((eval("ln(e)", 0.0) - 1.0).abs() < 1e-12);
        assert!((eval("log(1000)", 0.0) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn samples_evenly_and_drops_non_finite() {
        let expr = Expr::parse("t*t").unwrap();
        let points = expr.sample(-2.0, 2.0, 5);
        assert_eq!(points.len(), 5);
        assert!((points[0].0 + 2.0).abs() < 1e-12);
        assert!((points[4].1 - 4.0).abs() < 1e-12);
        // sqrt 在负半轴给出 NaN，应被过滤
        let root = Expr::parse("sqrt(t)").unwrap();
        let points = root.sample(-1.0, 1.0, 5);
        assert!(points.iter().all(|(_, y)| y.is_finite()));
        assert!(points.len() < 5);
    }

    #[test]
    fn reports_bad_input() {
        assert!(Expr::parse("").is_err());
        assert!(Expr::parse("sin(").is_err());
        assert!(Expr::parse("(1+2").is_err());
        assert!(Expr::parse("foo(1)").is_err());
        assert!(Expr::parse("1 $ 2").is_err());
        assert!(Expr::parse("1 2").is_err(), "多余记号应报错");
    }
}
