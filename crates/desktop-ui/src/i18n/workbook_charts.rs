//! English of the chart texts (X5-F): the chart edit dialog, the chart types of the Insert menu and the chart sheet placeholders.
//! Keys are the Korean texts exactly as the code writes them. Texts that already have an entry elsewhere (확인, 취소, 차트, 제목,
//! 없음, 위, 아래, 왼쪽, 오른쪽) are not repeated here.

pub(super) const ENTRIES: &[(&str, &str)] = &[
    ("차트 편집", "Edit chart"),
    ("유형", "Type"),
    ("가로 축 제목", "Horizontal axis title"),
    ("세로 축 제목", "Vertical axis title"),
    ("범례", "Legend"),
    ("데이터 레이블", "Data labels"),
    ("데이터 범위", "Data range"),
    ("계열 색", "Series colours"),
    ("세로 막대형", "Clustered column"),
    ("누적 세로 막대형", "Stacked column"),
    ("가로 막대형", "Clustered bar"),
    ("누적 가로 막대형", "Stacked bar"),
    ("꺾은선형", "Line"),
    ("영역형", "Area"),
    ("누적 영역형", "Stacked area"),
    ("원형", "Pie"),
    ("도넛형", "Doughnut"),
    ("분산형", "Scatter"),
    ("차트로 만들 데이터 범위를 선택하세요", "Select the data range to chart"),
    ("차트 시트", "Chart sheet"),
    ("대화 상자 시트", "Dialog sheet"),
    ("매크로 시트", "Macro sheet"),
];
