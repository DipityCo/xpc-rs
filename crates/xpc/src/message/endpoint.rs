use crate::rc::xpc_object;

xpc_object! {
    /// A way to connect to a listener, and the one way to pass a connection in a message.
    ///
    /// [`Listener::endpoint`](crate::connection::Listener::endpoint) makes one, and
    /// [`PeerConnection::connect_endpoint`](crate::connection::PeerConnection::connect_endpoint)
    /// connects through it. Once an anonymous listener stops, its endpoint no longer connects, as
    /// [`Listener::anonymous`](crate::connection::Listener::anonymous) describes. Two endpoints are
    /// equal when they lead to the same listener.
    ///
    /// See also [Apple's
    /// documentation](https://developer.apple.com/documentation/xpc/xpc_endpoint_t?language=objc).
    #[doc(alias = "xpc_endpoint_t", alias = "XPC_TYPE_ENDPOINT")]
    pub Endpoint: Endpoint
}
