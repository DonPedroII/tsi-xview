using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
using System.Windows.Forms;

namespace TsiSensorHelper
{
    [ComImport]
    [Guid("6f43a6f0-37fb-11d5-81cb-00b0d0403e92")]
    [InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    interface ICDRAcquire
    {
        [DispId(1102)]
        void AcquireImage(
            [MarshalAs(UnmanagedType.IDispatch)] object pImage,
            [MarshalAs(UnmanagedType.IDispatch)] object pViewSetItem);
    }

    [ComImport]
    [Guid("663fc806-b533-4707-9581-8ef4427efcba")]
    [InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    interface ICDRAcquire2
    {
        [DispId(2100)]
        void ResendImage([MarshalAs(UnmanagedType.IDispatch)] object pImage, [MarshalAs(UnmanagedType.IDispatch)] object pViewSetItem);
        [DispId(2101)]
        int IsResendAvailable();
        [DispId(2102)]
        bool EnableUserInterface { get; set; }
        [DispId(2103)]
        void CancelAutoRecovery();
        [DispId(2104)]
        bool EnableAutoRecovery { get; set; }
        [DispId(2105)]
        string ReadResendBufferInfo();
    }

    [ComVisible(true)]
    [Guid("a49a9f71-6b32-11d5-b4e2-00b0d0403ec5")]
    [InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    public interface ICDRAcquireEvents
    {
        [DispId(1)]
        void OnImageStatus(int mode);
        [DispId(2)]
        void OnDataReceived(int dataID, int numBytesReceived, int totalBytes, int status, ref bool cancelled);
    }

    [ComVisible(true)]
    [ClassInterface(ClassInterfaceType.None)]
    public class AcquireEventSink : ICDRAcquireEvents
    {
        private readonly Action<string> _emit;
        private readonly Func<bool> _isCancelled;
        public int LastMode = -1;

        public AcquireEventSink(Action<string> emit, Func<bool> isCancelled)
        {
            _emit = emit;
            _isCancelled = isCancelled;
        }

        public void OnImageStatus(int mode)
        {
            LastMode = mode;
            string label = "Status " + mode;
            switch (mode)
            {
                case 0: label = "Idle"; break;
                case 1: label = "Preparing sensor..."; break;
                case 2: label = "READY — Fire X-ray now"; break;
                case 3: label = "Exposure detected — reading image..."; break;
                case 4: label = "Processing image..."; break;
                case 5: label = "Image received"; break;
            }
            _emit("EVENT|mode=" + mode + "|" + label);
        }

        public void OnDataReceived(int dataID, int numBytesReceived, int totalBytes, int status, ref bool cancelled)
        {
            if (_isCancelled())
            {
                cancelled = true;
                return;
            }
            if (totalBytes > 0)
            {
                int pct = (int)Math.Min(100, (100L * numBytesReceived) / totalBytes);
                _emit("PROGRESS|Receiving X-ray (" + pct + "%)");
            }
        }
    }

    static class Program
    {
        private static readonly Guid ClsidCdrDataFactory = new Guid("169591b7-5a92-11d5-81ea-00b0d0403e92");
        private static readonly Guid ClsidCdrAcquireCtrl = new Guid("6c9d8966-37f2-11d5-81cb-00b0d0403e92");
        private static readonly Guid DiidAcquireEvents = new Guid("a49a9f71-6b32-11d5-b4e2-00b0d0403ec5");
        private static readonly string LogPath = Path.Combine(Path.GetTempPath(), "tsi_schick_last.log");

        static void LogLine(string msg)
        {
            try
            {
                File.AppendAllText(LogPath, DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss.fff") + "  " + msg + Environment.NewLine);
            }
            catch { }
        }

        static void EmitStatus(string msg)
        {
            LogLine("STATUS: " + msg);
            try
            {
                Console.WriteLine("STATUS|" + msg);
                Console.Out.Flush();
            }
            catch { }
        }

        [STAThread]
        static int Main(string[] args)
        {
            string cmd = (args.Length > 0 ? args[0] : "probe").ToLowerInvariant();
            try
            {
                if (cmd == "probe")
                {
                    Console.WriteLine(RunProbe());
                    return 0;
                }
                if (cmd == "twain-scan")
                {
                    Console.WriteLine(RunTwainScanOnly());
                    return 0;
                }
                if (cmd == "schick-acquire")
                {
                    try { File.WriteAllText(LogPath, "=== TSI-Xview Schick 33 Acquire Log ===" + Environment.NewLine); } catch { }
                    string outPath = GetArg(args, "--out");
                    if (string.IsNullOrEmpty(outPath))
                    {
                        outPath = Path.Combine(Path.GetTempPath(), "tsi_schick_" + Guid.NewGuid().ToString("N") + ".dcm");
                    }
                    Console.WriteLine(RunSchickAcquire(outPath));
                    return 0;
                }
                if (cmd == "schick-props")
                {
                    Console.WriteLine(RunSchickDialog(false));
                    return 0;
                }
                if (cmd == "schick-info")
                {
                    Console.WriteLine(RunSchickDialog(true));
                    return 0;
                }
                Console.WriteLine("{\"ok\":false,\"error\":\"Unknown command: " + Esc(cmd) + "\"}");
                return 2;
            }
            catch (Exception ex)
            {
                LogLine("FATAL: " + ex);
                Console.WriteLine("{\"ok\":false,\"error\":\"" + Esc(ex.GetBaseException().Message) + "\"}");
                return 1;
            }
        }

        static string GetArg(string[] args, string flag)
        {
            for (int i = 0; i < args.Length - 1; i++)
            {
                if (string.Equals(args[i], flag, StringComparison.OrdinalIgnoreCase))
                    return args[i + 1];
            }
            return null;
        }

        static string Esc(string s)
        {
            if (s == null) return "";
            StringBuilder sb = new StringBuilder(s.Length + 8);
            foreach (char c in s)
            {
                switch (c)
                {
                    case '\\': sb.Append("\\\\"); break;
                    case '"': sb.Append("\\\""); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < 32) sb.Append("\\u").Append(((int)c).ToString("x4"));
                        else sb.Append(c);
                        break;
                }
            }
            return sb.ToString();
        }

        static object GetProp(object obj, string name)
        {
            return obj.GetType().InvokeMember(name, BindingFlags.GetProperty, null, obj, null);
        }

        static void SetProp(object obj, string name, object val)
        {
            obj.GetType().InvokeMember(name, BindingFlags.SetProperty, null, obj, new object[] { val });
        }

        static object CallMethod(object obj, string name, params object[] args)
        {
            return obj.GetType().InvokeMember(name, BindingFlags.InvokeMethod, null, obj, args);
        }

        static string SafeStrProp(object obj, string name)
        {
            try
            {
                object v = GetProp(obj, name);
                return v != null ? v.ToString().Trim() : "";
            }
            catch { return ""; }
        }

        static int SafeIntMethod(object obj, string name)
        {
            try
            {
                object v = CallMethod(obj, name);
                return Convert.ToInt32(v);
            }
            catch { return -1; }
        }

        static bool SafeBoolMethod(object obj, string name)
        {
            try
            {
                object v = CallMethod(obj, name);
                return v is bool && (bool)v;
            }
            catch { return false; }
        }

        static object CreateAcquireCtrl()
        {
            Type t = Type.GetTypeFromProgID("CDRXray.AcquireCtrl.1");
            if (t == null) t = Type.GetTypeFromCLSID(ClsidCdrAcquireCtrl);
            if (t == null) throw new Exception("Schick CDRXray.AcquireCtrl.1 COM class is not registered.");
            return Activator.CreateInstance(t);
        }

        static object CreateCdrDataFactory()
        {
            Type t = Type.GetTypeFromCLSID(ClsidCdrDataFactory);
            if (t == null) throw new Exception("Schick CDRDataFactory COM class is not registered.");
            return Activator.CreateInstance(t);
        }

        static string RunProbe()
        {
            bool schickInstalled = false;
            bool schickDriverLoaded = false;
            string schickMenu = "";
            string schickModality = "";
            string schickDevice = "";
            string schickSensorId = "";
            string schickSensorSize = "";
            string schickSensorType = "";
            string schickError = "";

            try
            {
                Type t = Type.GetTypeFromProgID("CDRXray.AcquireCtrl.1");
                if (t == null) t = Type.GetTypeFromCLSID(ClsidCdrAcquireCtrl);
                if (t != null)
                {
                    object ctrl = Activator.CreateInstance(t);
                    schickInstalled = true;
                    schickDriverLoaded = SafeBoolMethod(ctrl, "IsDriverLoaded");
                    schickMenu = SafeStrProp(ctrl, "MenuName");
                    schickModality = SafeStrProp(ctrl, "Modality");
                    schickDevice = SafeStrProp(ctrl, "Device");
                    schickSensorId = SafeStrProp(ctrl, "SensorID");
                    schickSensorSize = SafeStrProp(ctrl, "SensorSize");
                    schickSensorType = SafeStrProp(ctrl, "SensorType");
                    Marshal.ReleaseComObject(ctrl);
                }
            }
            catch (Exception ex)
            {
                schickError = ex.GetBaseException().Message;
            }

            List<string> twainJson = new List<string>();
            string twainErr = "";
            try
            {
                List<TwainSource> sources = Twain32.EnumerateSources();
                foreach (TwainSource s in sources)
                {
                    twainJson.Add(
                        "{\"id\":" + s.Id +
                        ",\"product_name\":\"" + Esc(s.ProductName) +
                        "\",\"manufacturer\":\"" + Esc(s.Manufacturer) +
                        "\",\"product_family\":\"" + Esc(s.ProductFamily) + "\"}"
                    );
                }
            }
            catch (Exception ex)
            {
                twainErr = ex.GetBaseException().Message;
            }

            List<string> dsFiles = new List<string>();
            try
            {
                string tw32 = @"C:\Windows\twain_32";
                if (Directory.Exists(tw32))
                {
                    foreach (string f in Directory.GetFiles(tw32, "*.ds", SearchOption.AllDirectories))
                    {
                        dsFiles.Add("\"" + Esc(Path.GetFileName(f)) + "\"");
                    }
                }
            }
            catch { }

            return "{" +
                "\"ok\":true," +
                "\"schick_installed\":" + (schickInstalled ? "true" : "false") + "," +
                "\"schick_driver_loaded\":" + (schickDriverLoaded ? "true" : "false") + "," +
                "\"schick_menu\":\"" + Esc(schickMenu) + "\"," +
                "\"schick_modality\":\"" + Esc(schickModality) + "\"," +
                "\"schick_device\":\"" + Esc(schickDevice) + "\"," +
                "\"schick_sensor_id\":\"" + Esc(schickSensorId) + "\"," +
                "\"schick_sensor_size\":\"" + Esc(schickSensorSize) + "\"," +
                "\"schick_sensor_type\":\"" + Esc(schickSensorType) + "\"," +
                "\"schick_error\":\"" + Esc(schickError) + "\"," +
                "\"twain_sources\":[" + string.Join(",", twainJson.ToArray()) + "]," +
                "\"twain_ds_files\":[" + string.Join(",", dsFiles.ToArray()) + "]," +
                "\"twain_error\":\"" + Esc(twainErr) + "\"" +
                "}";
        }

        static string RunTwainScanOnly()
        {
            List<string> twainJson = new List<string>();
            List<TwainSource> sources = Twain32.EnumerateSources();
            foreach (TwainSource s in sources)
            {
                twainJson.Add(
                    "{\"id\":" + s.Id +
                    ",\"product_name\":\"" + Esc(s.ProductName) +
                    "\",\"manufacturer\":\"" + Esc(s.Manufacturer) +
                    "\",\"product_family\":\"" + Esc(s.ProductFamily) + "\"}"
                );
            }
            return "{\"ok\":true,\"twain_sources\":[" + string.Join(",", twainJson.ToArray()) + "]}";
        }

        static string RunSchickDialog(bool hardwareInfo)
        {
            object ctrl = CreateAcquireCtrl();
            using (Form host = new Form())
            {
                host.Text = "TSI-Xview — Schick Sensor";
                host.Size = new Size(1, 1);
                host.ShowInTaskbar = false;
                host.Opacity = 0.0;
                host.FormBorderStyle = FormBorderStyle.None;
                host.StartPosition = FormStartPosition.CenterScreen;
                host.Show();
                Application.DoEvents();
                try { SetProp(ctrl, "ParentWindow", host.Handle.ToInt32()); } catch { }
                try { CallMethod(ctrl, "Initialize"); } catch { }
                if (hardwareInfo)
                    CallMethod(ctrl, "DisplayHardwareInfo");
                else
                    CallMethod(ctrl, "ShowPropertiesDialog");
                try { CallMethod(ctrl, "Uninitialize"); } catch { }
                host.Close();
            }
            Marshal.ReleaseComObject(ctrl);
            return "{\"ok\":true}";
        }

        static string RunSchickAcquire(string outPath)
        {
            EmitStatus("Connecting to Schick 33 sensor...");
            object factory = CreateCdrDataFactory();
            object pImage = CallMethod(factory, "CreateUnassignedImage");
            object ctrl = CreateAcquireCtrl();

            LogLine("Pre-init Device=" + SafeStrProp(ctrl, "Device") +
                    " USBAutoDetect=" + SafeStrProp(ctrl, "USBAutoDetect") +
                    " AutoAcquire=" + SafeStrProp(ctrl, "AutoAcquire") +
                    " AutoAccept=" + SafeStrProp(ctrl, "AutoAccept") +
                    " TwelveBit=" + SafeStrProp(ctrl, "TwelveBitAcquisition") +
                    " ExposureTimeSecs=" + SafeStrProp(ctrl, "ExposureTimeSecs") +
                    " Calibrate=" + SafeStrProp(ctrl, "Calibrate") +
                    " DarkSub=" + SafeStrProp(ctrl, "DarkSub") +
                    " IsDriverLoaded=" + SafeBoolMethod(ctrl, "IsDriverLoaded") +
                    " Status=" + SafeIntMethod(ctrl, "GetImageStatus") +
                    " SensorType=" + SafeStrProp(ctrl, "SensorType") +
                    " SensorID=" + SafeStrProp(ctrl, "SensorID") +
                    " SensorSize=" + SafeStrProp(ctrl, "SensorSize"));

            bool userCancelled = false;
            IConnectionPoint cp = null;
            int cookie = 0;

            using (Form host = new Form())
            {
                host.Text = "TSI-Xview — X-Ray Sensor";
                host.Size = new Size(420, 148);
                host.BackColor = Color.FromArgb(20, 26, 34);
                host.ForeColor = Color.FromArgb(228, 236, 245);
                host.StartPosition = FormStartPosition.CenterScreen;
                host.FormBorderStyle = FormBorderStyle.FixedDialog;
                host.MaximizeBox = false;
                host.MinimizeBox = false;
                host.TopMost = true;

                Label statusLbl = new Label();
                statusLbl.Text = "Connecting to Schick 33 sensor...";
                statusLbl.Dock = DockStyle.Top;
                statusLbl.Height = 68;
                statusLbl.TextAlign = ContentAlignment.MiddleCenter;
                statusLbl.Font = new Font("Segoe UI", 11f, FontStyle.Bold);
                statusLbl.ForeColor = Color.FromArgb(120, 220, 255);

                Button cancelBtn = new Button();
                cancelBtn.Text = "Cancel";
                cancelBtn.Width = 110;
                cancelBtn.Height = 32;
                cancelBtn.Location = new Point((host.ClientSize.Width - 110) / 2, 74);
                cancelBtn.BackColor = Color.FromArgb(48, 58, 72);
                cancelBtn.ForeColor = Color.White;
                cancelBtn.FlatStyle = FlatStyle.Flat;
                cancelBtn.Click += (s, e) => { userCancelled = true; host.Close(); };

                host.Controls.Add(cancelBtn);
                host.Controls.Add(statusLbl);
                host.Show();
                host.Activate();
                host.BringToFront();
                Application.DoEvents();

                Action<string> onEvent = (ev) =>
                {
                    LogLine("COM " + ev);
                    if (ev.StartsWith("EVENT|"))
                    {
                        string[] parts = ev.Split('|');
                        if (parts.Length >= 3)
                        {
                            EmitStatus(parts[2]);
                            if (!host.IsDisposed)
                            {
                                statusLbl.Text = parts[2];
                                statusLbl.ForeColor = parts[1] == "mode=2"
                                    ? Color.FromArgb(72, 222, 130)
                                    : Color.FromArgb(120, 220, 255);
                                Application.DoEvents();
                            }
                        }
                    }
                    else if (ev.StartsWith("PROGRESS|"))
                    {
                        string msg = ev.Substring(9);
                        EmitStatus(msg);
                        if (!host.IsDisposed)
                        {
                            statusLbl.Text = msg;
                            Application.DoEvents();
                        }
                    }
                };

                try
                {
                    IConnectionPointContainer cpc = ctrl as IConnectionPointContainer;
                    if (cpc != null)
                    {
                        Guid iid = DiidAcquireEvents;
                        cpc.FindConnectionPoint(ref iid, out cp);
                        if (cp != null)
                        {
                            AcquireEventSink sink = new AcquireEventSink(onEvent, () => userCancelled);
                            cp.Advise(sink, out cookie);
                            LogLine("ICDRAcquireEvents advised cookie=" + cookie);
                        }
                    }
                }
                catch (Exception ex)
                {
                    LogLine("ICDRAcquireEvents advise warning: " + ex.Message);
                }

                try { SetProp(ctrl, "ParentWindow", host.Handle.ToInt32()); }
                catch (Exception ex) { LogLine("Set ParentWindow err: " + ex.Message); }

                try { SetProp(ctrl, "USBAutoDetect", true); }
                catch (Exception ex) { LogLine("Set USBAutoDetect err: " + ex.Message); }

                try { SetProp(ctrl, "AutoAcquire", true); }
                catch (Exception ex) { LogLine("Set AutoAcquire err: " + ex.Message); }

                try { SetProp(ctrl, "AutoAccept", true); }
                catch (Exception ex) { LogLine("Set AutoAccept err: " + ex.Message); }

                try
                {
                    ICDRAcquire2 acq2 = ctrl as ICDRAcquire2;
                    if (acq2 != null)
                    {
                        LogLine("ICDRAcquire2 available: EnableUI=" + acq2.EnableUserInterface +
                                " IsResend=" + acq2.IsResendAvailable() +
                                " ResendInfo=" + acq2.ReadResendBufferInfo());
                        try { acq2.EnableUserInterface = true; LogLine("Set EnableUserInterface=true"); }
                        catch (Exception ex) { LogLine("Set EnableUserInterface err: " + ex.Message); }
                    }
                    else
                    {
                        LogLine("ICDRAcquire2 QI returned null");
                    }
                }
                catch (Exception ex)
                {
                    LogLine("ICDRAcquire2 err: " + ex.Message);
                }

                bool initOk = SafeBoolMethod(ctrl, "Initialize");
                bool drvOk = SafeBoolMethod(ctrl, "IsDriverLoaded");
                LogLine("Initialize()=" + initOk + " IsDriverLoaded()=" + drvOk +
                        " Device=" + SafeStrProp(ctrl, "Device") +
                        " Status=" + SafeIntMethod(ctrl, "GetImageStatus") +
                        " SensorType=" + SafeStrProp(ctrl, "SensorType") +
                        " SensorID=" + SafeStrProp(ctrl, "SensorID") +
                        " SensorSize=" + SafeStrProp(ctrl, "SensorSize"));

                if (!initOk && !drvOk)
                {
                    LogLine("Trying Reinitialize()...");
                    initOk = SafeBoolMethod(ctrl, "Reinitialize");
                    drvOk = SafeBoolMethod(ctrl, "IsDriverLoaded");
                    LogLine("Reinitialize()=" + initOk + " IsDriverLoaded()=" + drvOk +
                            " Device=" + SafeStrProp(ctrl, "Device"));
                }

                if (!initOk && !drvOk)
                {
                    Cleanup(cp, cookie, ctrl, pImage, factory, host);
                    return "{\"ok\":false,\"error\":\"Sensor could not initialize. Check the USB cable and close any other X-ray app using the sensor.\"}";
                }

                statusLbl.Text = "READY — Fire X-Ray Now";
                statusLbl.ForeColor = Color.FromArgb(72, 222, 130);
                EmitStatus("READY — Fire X-Ray Now");
                host.Activate();
                host.BringToFront();
                Application.DoEvents();

                object viewSet = null;
                object vsItem = null;
                try
                {
                    viewSet = CallMethod(factory, "CreateUnassignedViewSet");
                    Type vst = Type.GetTypeFromProgID("CDRData.CDRViewSetItem.1");
                    if (vst != null)
                    {
                        vsItem = Activator.CreateInstance(vst);
                        try { SetProp(vsItem, "Number", (short)1); } catch { }
                        try { SetProp(vsItem, "Order", (short)1); } catch { }
                        try { SetProp(vsItem, "Type", (short)0); } catch { }
                        try { SetProp(vsItem, "Orientation", (short)0); } catch { }
                        try { SetProp(vsItem, "ViewRectLeft", (short)0); } catch { }
                        try { SetProp(vsItem, "ViewRectTop", (short)0); } catch { }
                        try { SetProp(vsItem, "ViewRectWidth", (short)200); } catch { }
                        try { SetProp(vsItem, "ViewRectHeight", (short)200); } catch { }
                        try { SetProp(vsItem, "DefaultWidth", (short)200); } catch { }
                        try { SetProp(vsItem, "DefaultHeight", (short)200); } catch { }
                        try { if (viewSet != null) CallMethod(viewSet, "Add", vsItem); } catch { }
                    }
                }
                catch (Exception ex)
                {
                    LogLine("ViewSetItem init warning: " + ex.GetBaseException().Message);
                }

                // First call directly with initialized ViewSetItem (ICDRAcquire requires non-null pViewSetItem)
                DateTime acqStart = DateTime.UtcNow;
                int timeoutSecs = 15;
                try
                {
                    object tv = GetProp(ctrl, "ExposureTimeSecs");
                    if (tv != null) timeoutSecs = Math.Max(5, Convert.ToInt32(tv));
                }
                catch { }
                try
                {
                    ICDRAcquire acq = ctrl as ICDRAcquire;
                    if (vsItem == null)
                    {
                        throw new Exception("Could not create CDRData.CDRViewSetItem.1");
                    }
                    LogLine("Calling ICDRAcquire.AcquireImage(pImage, vsItem)...");
                    if (acq != null)
                    {
                        acq.AcquireImage(pImage, vsItem);
                    }
                    else
                    {
                        CallMethod(ctrl, "AcquireImage", new DispatchWrapper(pImage), new DispatchWrapper(vsItem));
                    }
                    LogLine("AcquireImage returned cleanly. Status=" + SafeIntMethod(ctrl, "GetImageStatus"));
                }
                catch (Exception ex)
                {
                    double elapsedSecs = (DateTime.UtcNow - acqStart).TotalSeconds;
                    int hr = Marshal.GetHRForException(ex);
                    int postW = 0, postH = 0;
                    int postStatus = SafeIntMethod(ctrl, "GetImageStatus");
                    try { postW = Convert.ToInt32(GetProp(pImage, "Width")); } catch { }
                    try { postH = Convert.ToInt32(GetProp(pImage, "Height")); } catch { }
                    string extraDiag = "Elapsed=" + elapsedSecs.ToString("F1") + "s" +
                        " Status=" + postStatus +
                        " pImage=" + postW + "x" + postH +
                        " SensorType=" + SafeStrProp(ctrl, "SensorType") +
                        " SensorID=" + SafeStrProp(ctrl, "SensorID") +
                        " SensorSize=" + SafeStrProp(ctrl, "SensorSize");
                    try
                    {
                        ICDRAcquire2 acq2Post = ctrl as ICDRAcquire2;
                        if (acq2Post != null)
                            extraDiag += " IsResend=" + acq2Post.IsResendAvailable() + " ResendInfo=" + acq2Post.ReadResendBufferInfo();
                    }
                    catch { }
                    LogLine("AcquireImage(pImage, vsItem) threw HR=0x" + hr.ToString("X8") + ": " + ex.GetBaseException().Message + " | " + extraDiag);

                    // If pImage actually got populated despite the HRESULT, continue to export!
                    if (postW <= 0 || postH <= 0)
                    {
                        if (vsItem != null) { try { Marshal.ReleaseComObject(vsItem); } catch { } }
                        if (viewSet != null) { try { Marshal.ReleaseComObject(viewSet); } catch { } }
                        Cleanup(cp, cookie, ctrl, pImage, factory, host);
                        string friendlyErr;
                        if (hr == unchecked((int)0x80040001) && elapsedSecs >= Math.Max(4, timeoutSecs - 2))
                        {
                            friendlyErr = "No X-ray detected within " + timeoutSecs + "s. Click Start X-Ray Capture and expose again.";
                        }
                        else if (hr == unchecked((int)0x80040001))
                        {
                            friendlyErr = "Sensor did not accept the capture (check cable or close other X-ray apps, then try again).";
                        }
                        else
                        {
                            friendlyErr = "Schick acquire error (0x" + hr.ToString("X8") + "): " + ex.GetBaseException().Message;
                        }
                        return "{\"ok\":false,\"error\":\"" + Esc(friendlyErr) + "\"}";
                    }
                }

                if (vsItem != null) { try { Marshal.ReleaseComObject(vsItem); } catch { } }
                if (viewSet != null) { try { Marshal.ReleaseComObject(viewSet); } catch { } }

                int width = 0, height = 0, depth = 0, microns = 0;
                try { width = Convert.ToInt32(GetProp(pImage, "Width")); } catch { }
                try { height = Convert.ToInt32(GetProp(pImage, "Height")); } catch { }
                try { depth = Convert.ToInt32(GetProp(pImage, "Depth")); } catch { }
                try { microns = Convert.ToInt32(GetProp(pImage, "MicronsPerPixel")); } catch { }
                string sensorNum = SafeStrProp(pImage, "SensorNumber");
                string sensorType = SafeStrProp(pImage, "SensorType");
                LogLine("Post-acquire image: " + width + "x" + height + " depth=" + depth +
                        " microns=" + microns + " sn=" + sensorNum + " type=" + sensorType +
                        " cancelled=" + userCancelled);

                if (width <= 0 || height <= 0)
                {
                    Cleanup(cp, cookie, ctrl, pImage, factory, host);
                    return "{\"ok\":false,\"cancelled\":true,\"error\":\"No image received from sensor (timed out or cancelled).\"}";
                }

                EmitStatus("Saving captured X-ray (" + width + "x" + height + ")...");
                bool exported = false;
                try
                {
                    object r = CallMethod(pImage, "ExportDicomImage", outPath);
                    exported = (r is bool && (bool)r) && File.Exists(outPath);
                    LogLine("ExportDicomImage(" + outPath + ") => " + exported);
                }
                catch (Exception ex)
                {
                    LogLine("ExportDicomImage failed: " + ex.GetBaseException().Message);
                }

                if (!exported)
                {
                    string bmpPath = Path.ChangeExtension(outPath, ".bmp");
                    try
                    {
                        object pic = GetProp(pImage, "Picture");
                        if (pic != null)
                        {
                            Image img = PictureDispConverter.FromIPictureDisp(pic);
                            if (img != null)
                            {
                                img.Save(bmpPath, System.Drawing.Imaging.ImageFormat.Bmp);
                                img.Dispose();
                                outPath = bmpPath;
                                exported = File.Exists(outPath);
                                LogLine("Fallback Picture BMP => " + exported);
                            }
                        }
                    }
                    catch (Exception ex)
                    {
                        LogLine("Picture fallback failed: " + ex.GetBaseException().Message);
                    }
                }

                Cleanup(cp, cookie, ctrl, pImage, factory, host);

                if (!exported)
                {
                    return "{\"ok\":false,\"error\":\"Image captured (" + width + "x" + height + ") but could not export from sensor buffer.\"}";
                }

                return "{" +
                    "\"ok\":true," +
                    "\"file\":\"" + Esc(outPath) + "\"," +
                    "\"width\":" + width + "," +
                    "\"height\":" + height + "," +
                    "\"depth\":" + depth + "," +
                    "\"microns_per_px\":" + microns + "," +
                    "\"sensor_number\":\"" + Esc(sensorNum) + "\"," +
                    "\"sensor_type\":\"" + Esc(sensorType) + "\"" +
                    "}";
            }
        }

        static void Cleanup(IConnectionPoint cp, int cookie, object ctrl, object pImage, object factory, Form host)
        {
            if (cp != null && cookie != 0)
            {
                try { cp.Unadvise(cookie); } catch { }
            }
            try { CallMethod(ctrl, "Uninitialize"); } catch { }
            try { if (host != null && !host.IsDisposed) host.Close(); } catch { }
            try { if (pImage != null) Marshal.ReleaseComObject(pImage); } catch { }
            try { if (ctrl != null) Marshal.ReleaseComObject(ctrl); } catch { }
            try { if (factory != null) Marshal.ReleaseComObject(factory); } catch { }
        }
    }

    class PictureDispConverter : AxHost
    {
        private PictureDispConverter() : base("59EE46BA-677D-4d20-BF10-8D8067C8B3C4") { }
        public static Image FromIPictureDisp(object ipic)
        {
            return GetPictureFromIPictureDisp(ipic);
        }
    }

    class TwainSource
    {
        public uint Id;
        public string ProductName;
        public string Manufacturer;
        public string ProductFamily;
    }

    static class Twain32
    {
        [StructLayout(LayoutKind.Sequential, Pack = 2, CharSet = CharSet.Ansi)]
        struct TwVersion
        {
            public ushort MajorNum;
            public ushort MinorNum;
            public ushort Language;
            public ushort Country;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 34)]
            public string Info;
        }

        [StructLayout(LayoutKind.Sequential, Pack = 2, CharSet = CharSet.Ansi)]
        struct TwIdentity
        {
            public uint Id;
            public TwVersion Version;
            public ushort ProtocolMajor;
            public ushort ProtocolMinor;
            public uint SupportedGroups;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 34)]
            public string Manufacturer;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 34)]
            public string ProductFamily;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 34)]
            public string ProductName;
        }

        [UnmanagedFunctionPointer(CallingConvention.StdCall)]
        delegate ushort DsmEntryDelegate(
            ref TwIdentity origin,
            IntPtr dest,
            uint dg,
            ushort dat,
            ushort msg,
            IntPtr data);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        static extern IntPtr LoadLibrary(string path);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Ansi)]
        static extern IntPtr GetProcAddress(IntPtr hModule, string procName);

        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool FreeLibrary(IntPtr hModule);

        const uint DG_CONTROL = 0x0001;
        const ushort DAT_PARENT = 0x0004;
        const ushort DAT_IDENTITY = 0x0003;
        const ushort MSG_OPENDSM = 0x0301;
        const ushort MSG_CLOSEDSM = 0x0302;
        const ushort MSG_GETFIRST = 0x0004;
        const ushort MSG_GETNEXT = 0x0005;
        const ushort TWRC_SUCCESS = 0;

        public static List<TwainSource> EnumerateSources()
        {
            string[] cands = new string[]
            {
                @"C:\Windows\SysWOW64\TWAINDSM.dll",
                @"C:\Windows\twain_32.dll",
                "TWAINDSM.dll"
            };
            IntPtr hMod = IntPtr.Zero;
            int lastErr = 0;
            foreach (string path in cands)
            {
                hMod = LoadLibrary(path);
                if (hMod != IntPtr.Zero) break;
                lastErr = Marshal.GetLastWin32Error();
            }
            if (hMod == IntPtr.Zero)
            {
                throw new Exception("Could not load 32-bit TWAIN DSM (Win32 error " + lastErr + ").");
            }

            try
            {
                IntPtr proc = GetProcAddress(hMod, "DSM_Entry");
                if (proc == IntPtr.Zero)
                    throw new Exception("DSM_Entry export missing in TWAIN DSM.");
                DsmEntryDelegate dsm = (DsmEntryDelegate)Marshal.GetDelegateForFunctionPointer(proc, typeof(DsmEntryDelegate));

                TwIdentity app = new TwIdentity();
                app.Version.MajorNum = 1;
                app.ProtocolMajor = 2;
                app.ProtocolMinor = 4;
                app.SupportedGroups = 0x0003;
                app.Manufacturer = "TSI";
                app.ProductFamily = "Dental Imaging";
                app.ProductName = "TSI-Xview";

                IntPtr pHwnd = Marshal.AllocHGlobal(IntPtr.Size);
                try
                {
                    Marshal.WriteIntPtr(pHwnd, IntPtr.Zero);
                    ushort rc = dsm(ref app, IntPtr.Zero, DG_CONTROL, DAT_PARENT, MSG_OPENDSM, pHwnd);
                    if (rc != TWRC_SUCCESS)
                        throw new Exception("TWAIN MSG_OPENDSM failed with TWRC " + rc);

                    List<TwainSource> list = new List<TwainSource>();
                    int sz = Marshal.SizeOf(typeof(TwIdentity));
                    IntPtr pDs = Marshal.AllocHGlobal(sz);
                    try
                    {
                        TwIdentity empty = new TwIdentity();
                        Marshal.StructureToPtr(empty, pDs, false);
                        ushort rcIter = dsm(ref app, IntPtr.Zero, DG_CONTROL, DAT_IDENTITY, MSG_GETFIRST, pDs);
                        while (rcIter == TWRC_SUCCESS)
                        {
                            TwIdentity ds = (TwIdentity)Marshal.PtrToStructure(pDs, typeof(TwIdentity));
                            TwainSource item = new TwainSource();
                            item.Id = ds.Id;
                            item.ProductName = (ds.ProductName ?? "").Trim();
                            item.Manufacturer = (ds.Manufacturer ?? "").Trim();
                            item.ProductFamily = (ds.ProductFamily ?? "").Trim();
                            list.Add(item);

                            Marshal.StructureToPtr(empty, pDs, false);
                            rcIter = dsm(ref app, IntPtr.Zero, DG_CONTROL, DAT_IDENTITY, MSG_GETNEXT, pDs);
                        }
                    }
                    finally
                    {
                        Marshal.FreeHGlobal(pDs);
                        dsm(ref app, IntPtr.Zero, DG_CONTROL, DAT_PARENT, MSG_CLOSEDSM, pHwnd);
                    }
                    return list;
                }
                finally
                {
                    Marshal.FreeHGlobal(pHwnd);
                }
            }
            finally
            {
                FreeLibrary(hMod);
            }
        }
    }
}
