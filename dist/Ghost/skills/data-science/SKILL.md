---
name: data-science
description: Data analysis, exploration, visualization, and Jupyter notebook workflows
allowed-tools: ["Read", "Write", "Bash", "Glob"]
---

Perform data science workflows: EDA, analysis, visualization, and modeling.

## Exploratory Data Analysis (EDA)
1. Load data and inspect: shape, dtypes, head/tail, describe()
2. Missing values: count, percentage, pattern (MCAR / MAR / MNAR)
3. Distributions: histograms, box plots, value counts for categoricals
4. Correlations: heatmap, scatter matrix for numeric columns
5. Outliers: IQR method or z-score; flag for investigation, do not silently drop

## Analysis workflow
- State the hypothesis before running any test
- Choose the right test for the data type (t-test, chi-squared, ANOVA, etc.)
- Report effect size alongside p-value
- Always check assumptions (normality, homoscedasticity, independence)

## Visualization
- One message per chart; label axes and add units
- Colour-blind-safe palettes (avoid red-green alone)
- Include the data source and date in the chart title or caption
- Save to file with the script that produced it (reproducibility)

## Modeling
- Baseline first (mean, previous value, simple rule)
- Train/validation/test split before any feature engineering
- Cross-validate on the training set only
- Report metrics appropriate to the task (RMSE for regression, F1/AUC for classification)
- Document every feature engineering decision

## Notebooks
- One notebook per experiment; name it YYYYMMDD-topic.ipynb
- Restart kernel and run all before sharing
- Include a markdown summary cell at the top
