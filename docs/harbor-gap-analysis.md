# Funciones pendientes de Shelter frente a Harbor

Comparación de la copia de Harbor incluida en este repositorio con el prototipo de Shelter. Las funciones existentes en el código de Shelter todavía requieren validación en Fedora y pruebas interactivas completas. Los elementos de Harbor específicos de macOS necesitan equivalentes de Linux, no necesariamente una copia literal.

## 1. Descargas directas

Shelter intenta descargar URLs HTTP(S), permite elegir carpeta y muestra progreso. La pausa actual depende de que la conexión permanezca abierta.

- Recuperar descargas tras cerrar la aplicación, reiniciar o perder conexión.
- Reanudar mediante rangos HTTP cuando sea seguro, verificando que el recurso remoto no haya cambiado.
- Conservar el estado y los archivos parciales de forma segura durante pausas, fallos y reinicios.
- Reintentar errores temporales automáticamente y permitir reintentos manuales.
- Diferenciar errores de red, HTTP, espacio, permisos y archivos incompletos.
- Gestionar nombres sugeridos por el servidor, redirecciones y URLs sin nombre de archivo.
- Resolver conflictos con archivos existentes mediante una elección clara sin sobrescribirlos silenciosamente.
- Separar archivos temporales de los terminados y publicar los resultados de forma segura.
- Admitir varias conexiones por descarga cuando el servidor soporte rangos.
- Admitir cabeceras HTTP personalizadas.
- Resolver los casos especiales de enlaces de MediaFire que admite Harbor.

## 2. Cola, historial y operaciones

- Guardar la cola completa con origen, destino, estado, progreso y datos de recuperación; el historial actual no recupera transferencias activas.
- Limitar descargas simultáneas y mantener las restantes en espera.
- Elegir si las descargas nuevas empiezan inmediatamente o pausadas.
- Pausar, reanudar, cancelar y reintentar varias descargas; pausar y reanudar todas.
- Seleccionar varias filas y aplicar operaciones por lote.
- Gestionar y presentar por separado los estados activos, pausados, fallidos, cancelados y completados.
- Quitar registros conservando archivos o eliminar también los datos mediante una acción explícita.
- Limpiar completadas y fallidas por separado y ofrecer limpieza automática de completadas conservando los archivos.
- Guardar información suficiente para reintentar desde el historial.

## 3. Interfaz de usuario

- Navegación por todas, activas, pausadas, completadas, fallidas y canceladas.
- Lista con estado, progreso, tamaño, velocidad y tiempo restante claramente diferenciados.
- Vista de detalles completa y actualizada con origen, destino, tipo, tamaño y errores.
- Abrir archivo, mostrarlo en su carpeta y copiar la URL de origen.
- Menús contextuales, selección múltiple, acciones por estado e inspector para lotes.
- Vista y gestión de etiquetas.
- Estados vacíos, búsqueda sin resultados y errores claros.
- Accesibilidad: teclado, nombres accesibles, foco y lectores de pantalla.
- Ventanas y diálogos adaptados a GNOME.
- Integrar el logo elegido como icono; reemplazar nombres e identificadores internos de Harbor y el icono genérico del archivo de escritorio.

## 4. Etiquetas y organización

- Añadir y quitar etiquetas por descarga; mostrarlas y filtrar por ellas.
- Renombrar y eliminar etiquetas.
- Aplicarlas a varias descargas y persistirlas con la cola.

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
