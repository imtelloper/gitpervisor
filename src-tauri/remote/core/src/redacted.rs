//! PIN·키·입력 이벤트를 감싸는 타입(설계서 §11.6).
//!
//! 역직렬화 실패나 패닉 메시지에 구조체가 통째로 찍혀도 값이 나가지 않게 한다. 그래서 이 파일의 타입은
//! Debug 를 파생하지 않고 손으로 구현한다 — 구조 테스트(§12.3 ②)가 이 파일을 읽어 그것을 단언한다.

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Redacted<T>(T);

impl<T> Redacted<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &T {
        &self.0
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> std::fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacted_debug_never_prints_the_value() {
        let pin = Redacted::new(String::from("1234567"));
        assert_eq!(format!("{pin:?}"), "<redacted>");
        assert_eq!(format!("{:?}", Some(&pin)), "Some(<redacted>)");
        assert_eq!(pin.expose(), "1234567");
        // 와이어 모양은 감싸지 않은 값과 같아야 한다(transparent)
        assert_eq!(serde_json::to_string(&pin).unwrap(), "\"1234567\"");
    }
}
