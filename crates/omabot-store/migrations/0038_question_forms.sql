-- Preguntas ricas (#380): selección múltiple, varias preguntas por pasos y formularios con
-- valores por defecto. `questions.form` es el JSON de `QuestionForm` (la pregunta del bot, los
-- campos, si va por pasos y, ya respondida con `answer_form`, los valores). Nula en las
-- preguntas normales y en las anteriores.
ALTER TABLE questions ADD COLUMN form TEXT;
