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

- Detectar o seleccionar URLs de medios y consultar sus metadatos.
- Mostrar título, formatos disponibles, video, audio y resolución; establecer preferencias predeterminadas.
- Combinar audio y video mediante FFmpeg cuando corresponda.
- Mostrar progreso y errores, cancelar procesos secundarios y permitir reintentos o recuperación según el motor.
- Preparar ejecutables y dependencias de Linux y revisar sus licencias.

## 6. Torrents y magnets

- Abrir archivos `.torrent`, URLs de torrent y magnets; integrar un motor Linux.
- Consultar metadatos, previsualizar contenido y elegir archivos.
- Mostrar progreso, velocidades, pares y estado de siembra.
- Pausar, reanudar, cancelar y recuperar torrents; elegir descarga secuencial.
- Permitir o bloquear subidas, configurar siembra posterior y límite por proporción.
- Consultar, añadir, quitar y volver a anunciar trackers.
- Vigilar una carpeta para importar torrents y configurar puerto entrante.
- Registrar asociaciones de archivos y magnets en Linux.
- Gestionar archivos de control y recuperación sin pérdida de datos.

## 7. Red, velocidad y privacidad

- Límites globales de descarga y subida, valores predeterminados y perfiles de tráfico.
- Número de conexiones por descarga.
- Proxy e interfaz de red.
- Lista de bloqueo de IP para torrents.
- Evaluar una VPN privada para torrents equivalente a la opción experimental de Harbor.
- Mantener un comportamiento seguro ante la caída de la interfaz o VPN configurada.
- Revisar los datos privados guardados en historial, errores y registros.

El código de Harbor contiene controles individuales de límites, pero su interfaz está desactivada por una bandera de función en esta copia.

## 8. Ajustes de la aplicación

- Apariencia clara, oscura o del sistema.
- Carpetas predeterminadas para descargas y torrents y ubicación de archivos temporales.
- Concurrencia máxima e inicio automático o manual de descargas.
- Notificaciones, prevención de suspensión e inicio de sesión automático.
- Comportamiento del historial y ajustes de medios, torrents, velocidad, red y extensiones.

## 9. Entrada de enlaces e integración con el escritorio

- Pegar varios enlaces e importar enlaces desde un archivo; en Harbor la importación es experimental.
- Abrir torrents y magnets desde otras aplicaciones y recibir enlaces mediante una URL de aplicación.
- Integrar navegadores y extensiones compatibles con Linux.
- Evaluar un flujo para descargas que requieren una sesión de navegador.
- Notificaciones, abrir archivo o carpeta y registrar tipos de archivo mediante mecanismos de Linux.

La extensión de Safari es específica de macOS; las alternativas para Firefox y Chromium requieren diseño y validación propios.

## 10. CLI y agentes

- Añadir, listar, inspeccionar, pausar, reanudar, cancelar, reintentar y esperar descargas.
- Gestionar etiquetas, límites, ajustes y archivos de torrents.
- Ofrecer salida estructurada y un canal local seguro hacia la aplicación.
- Evitar duplicaciones en reintentos de solicitudes.
- Documentar e instalar una posible integración para agentes.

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
