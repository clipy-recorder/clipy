export interface InsightSegment {
  startMs: number;
  endMs: number;
  text: string;
}

export interface RecordingInsights {
  topics: { name: string; mentions: number }[];
  actionItems: string[];
  issues: string[];
}

const STOP_WORDS = new Set([
  "the", "and", "that", "this", "with", "have", "from", "there",
  "their", "what", "when", "where", "which", "will", "would",
  "could", "should", "about", "into", "then", "than", "them",
  "they", "been", "being", "were", "was", "are", "you", "your",
  "for", "but", "not", "can", "just", "like", "also", "its",
  "it's", "our", "out", "get", "got", "has", "had", "all", "some",
  "one", "two", "how", "why", "who", "okay", "yeah", "yes",
  "um", "uh", "so", "because", "very", "really", "more", "make",
  "made", "let", "lets", "going", "thing", "things", "i", "we",
  "he", "she", "they", "them", "my", "me", "us", "do", "did",
  "done", "now", "here", "up", "down", "right", "good", "great",
  "need", "issue", "issues", "problem", "problems", "fix", "still",
  "tomorrow"
]);

const ACTION_PATTERNS = [
  /\b(?:i|we)\s+(?:will|shall)\s+[^.!?]+/gi,
  /\b(?:i|we)'ll\s+[^.!?]+/gi,
  /\b(?:need to|needs to|have to|has to|must)\s+[^.!?]+/gi,
  /\b(?:todo|to-do|action item)\s*[:\-]?\s*[^.!?]+/gi,
  /\b(?:remember to|make sure to|don't forget to)\s+[^.!?]+/gi,
];

const ISSUE_PATTERNS = [
  /\b(?:problem|issue|bug|blocker|broken|error|fail(?:ed|ure)?|crash(?:es|ed)?)\b/i,
  /\b(?:doesn't work|not working|unable to|can't|cannot)\b/i,
];

export function analyzeRecording(
  segments: InsightSegment[],
): RecordingInsights {
  const transcript = segments
    .map((segment) => segment.text)
    .join(" ");

  // Topic analysis
  const words = transcript
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s-]/gu, " ")
    .split(/\s+/)
    .filter(
      (word) => word.length >= 3 && !STOP_WORDS.has(word),
    );

  const counts = new Map<string, number>();

  for (const word of words) {
    counts.set(word, (counts.get(word) ?? 0) + 1);
  }

  const topics = [...counts.entries()]
    .filter(([, count]) => count >= 2)
    .sort((a, b) => b[1] - a[1])
    .slice(0, 10)
    .map(([name, mentions]) => ({
      name,
      mentions,
    }));

  // Action item extraction
  const actionItems = ACTION_PATTERNS.flatMap(
    (pattern) => transcript.match(pattern) ?? [],
  )
    .map((item) => item.trim())
    .filter(Boolean);

  // Issue detection
  const sentences = transcript.split(/(?<=[.!?])\s+/);

  const issues = sentences
    .filter((sentence) =>
      ISSUE_PATTERNS.some((pattern) => pattern.test(sentence)),
    )
    .map((sentence) => sentence.trim())
    .filter(Boolean);

  return {
    topics,
    actionItems: [...new Set(actionItems)].slice(0, 20),
    issues: [...new Set(issues)].slice(0, 20),
  };
}