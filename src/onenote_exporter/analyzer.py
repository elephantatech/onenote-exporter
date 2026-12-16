"""
Analyze notes to identify which ones are good candidates for a public repo.

Two modes:
1. Heuristic (always available) — fast keyword + structure scoring
2. Claude AI (requires ANTHROPIC_API_KEY) — richer semantic analysis
"""

from __future__ import annotations

import os
import re
from dataclasses import dataclass

from .onenote import Page


PUBLIC_WORTHY_KEYWORDS = [
    # Technical how-tos
    r"\bhow.?to\b", r"\btutorial\b", r"\bguide\b", r"\bcheatsheet\b",
    r"\bquick.?ref", r"\bsetup\b", r"\binstall", r"\bconfigur",
    # Problem solving
    r"\btroubleshoot", r"\bfix\b", r"\bsolved\b", r"\bworkaround\b",
    r"\bpro.?tip\b", r"\btip(s)?\b",
    # Educational
    r"\bexplain", r"\blearn", r"\bunderstand", r"\bconcept",
    r"\bpattern\b", r"\bbest.?pract",
    # Code/tech
    r"\bsnippet\b", r"\bexample\b", r"\bcommand(s)?\b", r"\bscript\b",
    r"\bapi\b", r"\bregex\b", r"\balgorithm\b",
    # Reference material
    r"\breference\b", r"\bdocument", r"\bspec\b", r"\barchitecture\b",
]

PRIVATE_SIGNALS = [
    r"\bpassword\b", r"\bsecret\b", r"\btoken\b", r"\bcredential\b",
    r"\bprivate.?key\b", r"\bapi.?key\b", r"\bconfidential\b",
    r"\bpersonal\b", r"\bmy\s+\w+\s+(account|login|card|ssn|dob)\b",
    r"\bphone\b", r"\baddress\b", r"\bbirthday\b",
]


@dataclass
class AnalysisResult:
    page: Page
    is_public_worthy: bool
    confidence: float          # 0.0 – 1.0
    reason: str
    suggested_category: str    # e.g. "devops", "python", "general"


def _heuristic_score(title: str, body: str) -> tuple[float, str, str]:
    text = (title + "\n" + body).lower()

    # Immediate disqualifiers
    for pattern in PRIVATE_SIGNALS:
        if re.search(pattern, text, re.IGNORECASE):
            return 0.0, "Contains private/sensitive information", "private"

    # Score based on public-worthy keywords
    hits = sum(1 for p in PUBLIC_WORTHY_KEYWORDS if re.search(p, text, re.IGNORECASE))
    has_code = "```" in body or bool(re.search(r"^\s{4}", body, re.MULTILINE))
    has_headers = bool(re.search(r"^#{1,4} ", body, re.MULTILINE))
    word_count = len(body.split())

    score = 0.0
    reasons = []

    if hits >= 3:
        score += 0.4
        reasons.append(f"{hits} public-worthy keywords")
    elif hits >= 1:
        score += 0.2
        reasons.append(f"{hits} public-worthy keyword(s)")

    if has_code:
        score += 0.25
        reasons.append("contains code blocks")

    if has_headers:
        score += 0.15
        reasons.append("well-structured with headers")

    if word_count > 200:
        score += 0.15
        reasons.append(f"substantial content ({word_count} words)")
    elif word_count > 50:
        score += 0.05

    # Guess category from title/content
    category = _guess_category(title + " " + body[:500])

    reason = "; ".join(reasons) if reasons else "minimal public value detected"
    return min(score, 1.0), reason, category


def _guess_category(text: str) -> str:
    text = text.lower()
    categories = {
        "python": [r"\bpython\b", r"\bdjango\b", r"\bflask\b", r"\bfastapi\b"],
        "javascript": [r"\bjavascript\b", r"\btypescript\b", r"\bnode\b", r"\breact\b", r"\bnext\.js\b"],
        "devops": [r"\bdocker\b", r"\bkubernetes\b", r"\bk8s\b", r"\bci/cd\b", r"\bterraform\b", r"\baws\b", r"\bcloud\b"],
        "git": [r"\bgit\b", r"\bcommit\b", r"\bbranch\b", r"\bpull.?request\b"],
        "linux": [r"\blinux\b", r"\bbash\b", r"\bshell\b", r"\bterminal\b", r"\bssh\b"],
        "database": [r"\bsql\b", r"\bpostgres\b", r"\bmysql\b", r"\bmongo\b", r"\bquery\b"],
        "ai-ml": [r"\bai\b", r"\bmachine.?learning\b", r"\bllm\b", r"\bgpt\b", r"\bprompt\b"],
        "productivity": [r"\bworkflow\b", r"\bproductiv", r"\bautomation\b", r"\bnotion\b", r"\bobsidian\b"],
    }
    for cat, patterns in categories.items():
        if any(re.search(p, text) for p in patterns):
            return cat
    return "general"


def analyze_heuristic(page: Page, markdown_body: str) -> AnalysisResult:
    score, reason, category = _heuristic_score(page.title, markdown_body)
    return AnalysisResult(
        page=page,
        is_public_worthy=score >= 0.4,
        confidence=score,
        reason=reason,
        suggested_category=category,
    )


def analyze_with_claude(page: Page, markdown_body: str) -> AnalysisResult:
    """Use Claude AI for richer analysis. Falls back to heuristic if no API key."""
    api_key = os.environ.get("ANTHROPIC_API_KEY")
    if not api_key:
        return analyze_heuristic(page, markdown_body)

    try:
        import anthropic

        client = anthropic.Anthropic(api_key=api_key)
        # Truncate to avoid large token bills
        excerpt = markdown_body[:2000]

        message = client.messages.create(
            model="claude-haiku-4-5",
            max_tokens=256,
            messages=[
                {
                    "role": "user",
                    "content": (
                        f"Analyze this personal note and decide if it's worth sharing publicly as a "
                        f"knowledge-base article that would help other people.\n\n"
                        f"Title: {page.title}\n\n"
                        f"Content (excerpt):\n{excerpt}\n\n"
                        f"Reply in this exact format (one line each):\n"
                        f"PUBLIC: yes|no\n"
                        f"CONFIDENCE: 0.0-1.0\n"
                        f"REASON: brief reason\n"
                        f"CATEGORY: single word category\n"
                        f"\nDo not share if it contains private/sensitive info, personal details, "
                        f"or is purely a personal journal entry."
                    ),
                }
            ],
        )

        text = message.content[0].text
        pub = "yes" in re.search(r"PUBLIC:\s*(\w+)", text, re.I).group(1).lower()
        conf_match = re.search(r"CONFIDENCE:\s*([\d.]+)", text)
        confidence = float(conf_match.group(1)) if conf_match else 0.5
        reason_match = re.search(r"REASON:\s*(.+)", text)
        reason = reason_match.group(1).strip() if reason_match else "AI analysis"
        cat_match = re.search(r"CATEGORY:\s*(\w+)", text)
        category = cat_match.group(1).lower() if cat_match else "general"

        return AnalysisResult(
            page=page,
            is_public_worthy=pub,
            confidence=confidence,
            reason=reason,
            suggested_category=category,
        )

    except Exception:
        return analyze_heuristic(page, markdown_body)
