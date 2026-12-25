import { describe, expect, test } from "vitest";
import { joinWrappedLines } from "./joinWrappedLines";

const characters = (text: string) => text.replace(/[\s\u00ad]/gu, "");

describe("合并断行", () => {
  test.each([
    ["中文论文", "我们提出一种新的文本\n检索方法，并在公开数据集上\n验证其效果。", "我们提出一种新的文本检索方法，并在公开数据集上验证其效果。"],
    ["英文论文", "In this paper,  \n  we study the inter\u00ad\nnational state-of-\nthe-art results.", "In this paper, we study the international state-of-the-art results."],
    ["段内软连字符", "An in\u00adterval\nof 10 seconds.", "An interval of 10 seconds."],
    ["空行和换行符", "A\r\nB\r\n\r\nC\rD\r \r甲\n乙\n\n", "A B\r\n\r\nC D\r \r甲乙\n\n"],
    ["中英文之间有空格", "使用 PDF 文档测试\nDewClip\n的输出。", "使用 PDF 文档测试 DewClip 的输出。"],
    ["全角标点紧贴英文", "使用 PDF 文档测试 DewClip\n，验证\nPDF\n内容。", "使用 PDF 文档测试 DewClip，验证 PDF 内容。"],
    ["各段间距独立", "使用 PDF\n文件\n\n导出为\nPDF\n文件", "使用 PDF 文件\n\n导出为PDF文件"],
    ["日文直接相连", "この論文では、文書の\n改行を調べ\nます。", "この論文では、文書の改行を調べます。"],
    ["韩文单词", "새로운 방법을\n제안합니다.", "새로운 방법을 제안합니다."],
    ["编号、符号及续行", "方法如下\n1. Collect all the results\nfrom each experiment\n• Review all the results\nbefore publication\n- Done", "方法如下\n1. Collect all the results from each experiment\n• Review all the results before publication\n- Done"],
    ["中文列表", "一、研究背景\n本研究分析用户的阅读体验。\n（二）下一步\n继续收集新的实验数据。", "一、研究背景\n本研究分析用户的阅读体验。\n（二）下一步\n继续收集新的实验数据。"],
    ["短标题", "2.1 方法\n我们提出一种新的方法来处理\n文档里的断行。", "2.1 方法\n我们提出一种新的方法来处理文档里的断行。"],
    ["中文无编号标题", "摘要\n本文研究了大规模文档检索中的断行问题，\n提出一种新的方法。", "摘要\n本文研究了大规模文档检索中的断行问题，提出一种新的方法。"],
    ["英文无编号标题", "Abstract\r\nWe present a method for joining lines\r\nin scientific papers.", "Abstract\r\nWe present a method for joining lines in scientific papers."],
    ["首行恰好占三分之一", "摘要\n第一篇论文。", "摘要第一篇论文。"],
    ["短首行有标点", "例如，\n这个方法适用于多种不同类型的文档。", "例如，这个方法适用于多种不同类型的文档。"],
    ["短首行有软连字符", "inter\u00ad\nnational collaboration is essential.", "international collaboration is essential."],
    ["只有首行可以是无编号标题", "研究团队分析了大量文档，并将\n摘要\n作为检索依据。", "研究团队分析了大量文档，并将摘要作为检索依据。"],
    ["参考文献中的作者缩写", "参考文献\nJ. Uszkoreit, L. Jones,\nA. N. Gomez, L. Kaiser, and I. Polosukhin.", "参考文献\nJ. Uszkoreit, L. Jones, A. N. Gomez, L. Kaiser, and I. Polosukhin."],
    ["相邻字母选项", "Which color do you prefer?\nA. Red\nB. Green\nC. Blue", "Which color do you prefer?\nA. Red\nB. Green\nC. Blue"],
    ["中文选项", "请选择颜色\nA.红色\nB.绿色\nC.蓝色", "请选择颜色\nA.红色\nB.绿色\nC.蓝色"],
    ["小写字母选项和右括号", "Select a color\ra. Red\rb. Green\rd) Blue", "Select a color\ra. Red\rb. Green\rd) Blue"],
    ["字母不连续时合并作者名", "Authors include\nA. Smith and\nC. Jones.", "Authors include A. Smith and C. Jones."],
    ["短列表项", "• 总结\n下面列出本次实验的详细结果\n和讨论。", "• 总结\n下面列出本次实验的详细结果和讨论。"],
    ["单独一行的列表符号", "附录\n-\na", "附录\n-\na"],
    ["段内换行的数字", "参与实验的共有\n20\n人", "参与实验的共有20人"],
    ["中日文字占两格", "1. 结果分析\nABCDEFGHIJKL\nand more", "1. 结果分析ABCDEFGHIJKL and more"],
    ["全角段首缩进", "　　第一段正文\n继续\n　　第二段正文\n继续", "　　第一段正文继续\n　　第二段正文继续"],
    ["代码缩进", "if (ready) {\n    const count = 1;\n\treturn count;\n}", "if (ready) {\n    const count = 1;\n\treturn count;\n}"],
    ["表格", "数据如下\n样本  精度  召回率\nA\t93%\t92%\n以上为\n实验结果。", "数据如下\n样本  精度  召回率\nA\t93%\t92%\n以上为实验结果。"],
    ["无空行的段落", "这段文字的开头占满了一行\n中间还有一整行文字需要相连\n完毕。”\n下面这一段也有很多文字需要\n合并。", "这段文字的开头占满了一行中间还有一整行文字需要相连完毕。”\n下面这一段也有很多文字需要合并。"],
    ["英文短行分段", "These lines wrap across the page\rwithout a blank line in between\rsentences.\rAnother paragraph begins on\rthe next line.", "These lines wrap across the page without a blank line in between sentences.\rAnother paragraph begins on the next line."],
    ["整行末尾的句号", "This line fills the whole page.\nThe following one still needs\na continuation.", "This line fills the whole page. The following one still needs a continuation."],
    ["单行", "DewClip", "DewClip"],
    ["仅空行", "\r\n \t\r\n\n", "\r\n \t\r\n\n"],
  ])("%s", (_name, input, expected) => {
    const joined = joinWrappedLines(input);
    expect(characters(joined)).toBe(characters(input));
    expect(joinWrappedLines(joined)).toBe(joined);
    expect(joined).toBe(expected);
  });
});
