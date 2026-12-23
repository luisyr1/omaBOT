import QtQuick
import qs.Commons
import qs.Commons as Commons

// Todo el texto del complemento pasa por aquí: siempre plano, sin HTML ni enlaces.
Text {
  textFormat: Text.PlainText
  color: Commons.Color.popups.text
  font.family: Style.font.family
  font.pixelSize: Style.font.body
  elide: Text.ElideRight
}
