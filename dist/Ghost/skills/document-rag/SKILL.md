---
name: document-rag
description: Parse documents, build retrieval index, and answer questions from the document content
allowed-tools: ["Read", "Write", "Glob", "Grep", "Bash"]
---

Parse documents and answer questions using retrieval-augmented generation.

## Document parsing
Supported formats: PDF, DOCX, Markdown, plain text, HTML, CSV, code files.
1. Extract full text, preserving structure (headings, tables, lists)
2. Split into chunks of ~512 tokens with 10% overlap
3. Store chunk metadata: source file, page/section, chunk index

## Retrieval
Given a question:
1. Identify key terms and concepts from the question
2. Search chunks for exact terms (grep) and semantic proximity (keyword expansion)
3. Retrieve top-5 most relevant chunks
4. Re-rank: prefer chunks with more query terms + prefer earlier in document

## Answer synthesis
1. Read retrieved chunks in full
2. Synthesise a direct answer using only information from the chunks
3. Cite each claim: [Source: filename, section/page N]
4. If the answer is not in the documents, say so explicitly — do not hallucinate

## Multi-document Q&A
When multiple documents are involved:
- Note which document each piece of information comes from
- Flag contradictions between documents
- Prefer the most recent document when sources conflict on facts
