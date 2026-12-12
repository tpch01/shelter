# Funciones pendientes de Shelter frente a Harbor

Comparación de la copia de Harbor incluida en este repositorio con el prototipo de Shelter. Las funciones existentes en el código de Shelter todavía requieren validación en Fedora y pruebas interactivas completas. Los elementos de Harbor específicos de macOS necesitan equivalentes de Linux, no necesariamente una copia literal.

## 1. Descargas directas

Implementado en `feature/direct-download-engine` y verificado con pruebas
automatizadas en macOS. Quedan por validar la interacción gráfica en Fedora y
el funcionamiento con el servicio público de MediaFire.

- [x] Recuperar registros de descargas interrumpidas y permitir reanudarlas o reintentarlas.
- [x] Reanudar por rangos HTTP comprobando la URL final, el ETag fuerte, el rango y su longitud.
- [x] Guardar el estado y los bytes confirmados en archivos parciales separados del destino final.
- [x] Reintentar errores transitorios y ofrecer reintentos manuales.
- [x] Distinguir errores de red, HTTP, espacio, permisos y respuestas incompletas.
- [x] Usar el nombre del servidor, el de la URL después de redirecciones o un nombre genérico.
- [x] Resolver conflictos con **Keep Both** y publicar el archivo de forma atómica sin sobrescribir.
- [x] Usar dos conexiones de forma opcional cuando el servidor y el tamaño lo permiten.
- [x] Admitir cabeceras HTTP personalizadas sin guardar sus valores en el registro de recuperación.
- [x] Resolver archivos y carpetas públicas de MediaFire.

## 2. Cola, historial y operaciones

Implementado para las descargas directas. Los motores de medios y torrents
siguen en sus propios puntos. Las pruebas automatizadas pasaron en macOS.

- [x] Guardar en la cola el origen, destino, estado y progreso recuperable.
- [x] Limitar descargas simultáneas y mantener en espera las restantes.
- [x] Configurar el inicio automático o agregar descargas pausadas.
- [x] Pausar, reanudar, cancelar o reintentar una selección. Pausar o reanudar toda la cola.
- [x] Seleccionar varias filas y aplicar operaciones en lote.
- [x] Filtrar por estados activos, en espera, pausados, fallidos, cancelados y completados.
- [x] Quitar registros conservando sus archivos o enviar los datos conocidos a la papelera con confirmación.
- [x] Limpiar completadas y fallidas por separado. Configurar la limpieza automática de nuevas completadas conservando los archivos.
- [x] Conservar la información necesaria para volver a descargar desde las nuevas entradas del historial.

## 3. Interfaz de usuario

Implementada para las descargas directas. La compilación y las pruebas
automatizadas pasaron en macOS. Queda la validación visual y con un lector
de pantalla en GNOME.

- [x] Navegar por todas las descargas y por los estados activas, en espera, pausadas, completadas, fallidas y canceladas.
- [x] Mostrar estado, avance, tamaño, velocidad y tiempo restante.
- [x] Consultar detalles en vivo con origen, destino, tipo, tamaño y errores.
- [x] Abrir el archivo o su carpeta y copiar la URL de origen.
- [x] Usar menús contextuales, selección múltiple e inspector con acciones por lote.
- [x] Ver, filtrar y administrar etiquetas.
- [x] Distinguir una lista vacía de una búsqueda sin resultados y mostrar errores.
- [x] Añadir nombres accesibles, foco en los formularios y atajos de teclado.
- [x] Adaptar la ventana a pantallas estrechas y usar controles de GTK y libadwaita.
- [x] Integrar el icono elegido, el lanzador y la identidad `io.github.tpch01.Shelter`.

## 4. Etiquetas y organización

Las operaciones de etiquetas para descargas directas se incorporaron con la
interfaz del punto 3.

- [x] Añadir, quitar, mostrar y filtrar etiquetas de una descarga.
- [x] Renombrar y eliminar etiquetas.
- [x] Editar etiquetas de varias descargas y conservarlas en la cola y en el historial.

## 5. Descargas de video y audio

- [x] Consultar metadatos de una URL desde **Descargar video o audio…**.
- [x] Mostrar título, formatos y resolución y guardar el formato predeterminado.
- [x] Combinar pistas de audio y video mediante FFmpeg y permitir extracción a MP3.
- [x] Mostrar progreso y errores, detener el motor y sus procesos al pausar o cancelar y recuperar fragmentos cuando el origen lo permite.
- [x] Documentar las dependencias externas y sus licencias en [NOTICE.md](../NOTICE.md).
- [ ] Validar las dependencias y el flujo de medios en Fedora. La prueba local comprobó la extracción a MP3 en macOS.

## 6. Torrents y magnets

- [x] Abrir archivos `.torrent`, URLs de torrent y magnets con aria2-next.
- [x] Consultar metadatos, previsualizar el contenido y elegir archivos.
- [x] Mostrar progreso, velocidades, pares y estado de siembra.
- [x] Pausar, reanudar, cancelar, conservar el estado y elegir descarga secuencial.
- [x] Controlar subidas y configurar siembra posterior por proporción.
- [x] Añadir y excluir trackers al crear o pausar la descarga, consultarlos y volver a anunciar durante la descarga.
- [x] Vigilar una carpeta para abrir el diálogo de importación y configurar el puerto entrante.
- [x] Declarar asociaciones de torrents y magnets en el lanzador de Linux.
- [x] Guardar el estado del motor aparte y publicar únicamente los archivos seleccionados sin sobreescribir archivos existentes.
- [x] Previsualizar un magnet y descargar únicamente el archivo seleccionado desde un par local de prueba.
- [x] Ejecutar varios torrents dentro del límite de concurrencia y distribuir el límite de subida entre los motores activos.
- [ ] Verificar en Fedora la compilación de aria2-next, las asociaciones y los magnets públicos. Las pruebas locales de `.torrent` y magnet pasaron en macOS.

## 7. Red, velocidad y privacidad

- [x] Repartir el límite global de descarga entre HTTP y los motores activos, limitar subidas de torrents y conservar los perfiles de tráfico.
- [x] Configurar de una a ocho conexiones por descarga HTTP.
- [x] Configurar proxy HTTP e interfaz para torrents y sus metadatos.
- [x] Importar una lista local de bloqueo de IPv4 e IPv6 para torrents.
- [x] Seleccionar, importar, conectar y desconectar perfiles de VPN desde Shelter mediante NetworkManager en Linux.
- [x] Exigir que la interfaz elegida exista al arrancar el motor y detenerlo si cambian sus direcciones.
- [x] Mantener las cabeceras en memoria y permitir omitir los enlaces de las nuevas entradas del historial.
- [ ] Verificar la importación y las conexiones de WireGuard y OpenVPN en Linux, incluida la caída y la reconexión del túnel. El DNS del equipo sigue la configuración del sistema.

El código de Harbor contiene controles individuales de límites, pero su interfaz está desactivada por una bandera de función en esta copia.

## 8. Ajustes de la aplicación

- [x] Apariencia clara, oscura o del sistema.
- [x] Carpetas iniciales para descargas y torrents, y carpeta temporal en el mismo sistema de archivos que el destino.
- [x] Concurrencia máxima e inicio automático o manual de descargas.
- [x] Notificaciones de resultado, inhibición de suspensión y arranque al iniciar sesión en Linux.
- [x] Historial y ajustes de medios, torrents, velocidad, red y registro de extensiones.
- [ ] Verificar notificaciones, inhibición, arranque y selección de carpetas en una sesión de GNOME en Fedora.

## 9. Entrada de enlaces e integración con el escritorio

- [x] Pegar e importar varios enlaces desde un archivo UTF-8 y validar la lista antes de encolar.
- [x] Abrir torrents, magnets y enlaces `shelter://add?url=…` mediante el escritorio.
- [x] Extensiones para Firefox y Chromium con conexión local y menú contextual.
- [x] Evaluar el trabajo con sesiones del navegador. El flujo admite enlaces firmados y cabeceras entregadas explícitamente al gestor.
- [x] Notificaciones y acciones para abrir el archivo o revelarlo en su carpeta.
- [ ] Verificar las asociaciones y cargar las extensiones en Firefox y Chromium en Fedora. Los manifiestos se preparan para instalación manual.

## 10. CLI y agentes

- [x] Añadir, listar, inspeccionar, pausar, reanudar, cancelar, reintentar y esperar descargas con `shelter-cli`.
- [x] Gestionar etiquetas, límites, ajustes y archivos de torrents desde la CLI.
- [x] Salida JSON y socket Unix privado con verificación de credenciales del mismo usuario.
- [x] Identificador de solicitud persistente para reintentar un alta sin duplicarla.
- [x] Skill de Codex empaquetada con `make install-agent` y guía de uso.

## 11. Fiabilidad y pruebas

- Probar gráficamente carpetas, filtros, historial y botones.
- Probar reinicios, interrupciones de red, errores de disco y archivos parciales.
- Probar archivos grandes, concurrencia y los motores futuros de medios y torrents.
- Validar en Fedora y otras distribuciones; automatizar compilación y pruebas Linux en CI.
- Revisar rendimiento de listas grandes, seguridad y durabilidad del almacenamiento.

## 12. Distribución y documentación

- Crear y probar RPM para Fedora, DEB y AppImage; decidir sobre Arch/AUR.
- Instalar icono, archivo `.desktop`, tipos de archivo y asociaciones.
- Preparar versiones, notas de lanzamiento y publicación.
- Completar el inventario de licencias y avisos de terceros antes de distribuir binarios.
- Documentar instalación y solución de problemas para los paquetes que existan.
