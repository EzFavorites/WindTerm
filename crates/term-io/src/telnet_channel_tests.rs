    use super::*;

    #[test]
    fn escape_iac_doubles_only_0xff() {
        assert_eq!(escape_iac(b"ls\r\n"), b"ls\r\n".to_vec());
        assert_eq!(
            escape_iac(&[b'a', 0xFF, b'b']),
            vec![b'a', 0xFF, 0xFF, b'b']
        );
        assert_eq!(escape_iac(&[0xFF, 0xFF]), vec![0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn keepalive_zero_means_off_and_other_values_are_seconds() {
        // 出厂 0 = 不发；SSH 把同一字段解释成 ServerAliveInterval，Telnet 这里
        // 必须逐秒照用，不能自己夹一个「最小 10 秒」之类的值。
        assert_eq!(keepalive_interval(0), None);
        assert_eq!(keepalive_interval(1), Some(Duration::from_secs(1)));
        assert_eq!(keepalive_interval(3600), Some(Duration::from_secs(3600)));
    }

    #[test]
    fn clamp_u16_saturates_at_u16_max() {
        assert_eq!(clamp_u16(0), 0);
        assert_eq!(clamp_u16(80), 80);
        assert_eq!(clamp_u16(u16::MAX as usize), u16::MAX);
        assert_eq!(clamp_u16(usize::MAX), u16::MAX);
    }

    #[test]
    fn telnet_error_display_is_actionable() {
        let err = TelnetError::Connect {
            host: "127.0.0.1".to_string(),
            port: 23,
            detail: "Connection refused".to_string(),
        };
        let text = err.to_string();
        assert!(text.contains("127.0.0.1:23"), "{text}");
        assert!(text.contains("Connection refused"), "{text}");
        assert!(TelnetError::MissingHost.to_string().contains("主机名"));
    }

    /// `apply_tcp_options` 必须把配置里的两个 socket 开关真正设到底层 fd 上。
    /// 这是「控件写回配置 → 配置影响运行时」这条链的最后半截：勾了框却没设，
    /// 端点上读回来的值就是 false。
    #[test]
    fn applied_tcp_options_are_readable_back_from_the_socket() {
        // 一对回环连接：不对外服务，纯本地 socket。
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (server, _) = listener.accept().unwrap();

        let sock = socket2::SockRef::from(&client);
        let mut config = SessionConfig::new(Protocol::Telnet);
        config.tcp_keep_alive = true;
        config.tcp_low_delay = true;
        apply_tcp_options(&client, &config);
        assert_eq!(sock.keepalive().unwrap(), true, "SO_KEEPALIVE 没设上");
        assert_eq!(sock.tcp_nodelay().unwrap(), true, "TCP_NODELAY 没设上");

        // 关掉同样要生效：从 true 翻回 false，证明不是「只能开不能关」。
        config.tcp_keep_alive = false;
        config.tcp_low_delay = false;
        apply_tcp_options(&client, &config);
        assert_eq!(sock.keepalive().unwrap(), false);
        assert_eq!(sock.tcp_nodelay().unwrap(), false);

        drop(server);
    }
