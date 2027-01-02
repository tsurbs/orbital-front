//! Embedded compact Metal Shading Language (MSL) library compiled at runtime.
//!
//! Compact formatting (stripped comments and indentation) minimizes `.const` binary
//! footprint while preserving readable line breaks for Metal shader diagnostics.

pub const SHADER_SOURCE: &str = r#"#include <metal_stdlib>
using namespace metal;
struct VertexIn{packed_float3 position;packed_float3 normal;packed_float2 uv;packed_float4 color;};
struct GpuInstance{float4x4 model;float4 color;float4 material;};
struct PointLight{float4 pos_radius;float4 color_intensity;};
struct FrameUniforms{float4x4 view_proj;float4x4 shadow_vp;float4 camera_pos;float4 camera_fwd;float4 camera_right;float4 camera_up;float4 sun_dir;float4 sun_color;float4 screen_params;float4 fx_params;float4 b_zen;float4 b_hor;float4 b_pol;float4 b_ocn;float4 w_params;float4 wind_params;float4 grass_pushers[4];};
struct HudQuad{float4 rect;float4 uv_rect;float4 color;float4 params;};
struct FullscreenOut{float4 position [[position]];float2 uv;};
struct SceneOut{float4 position [[position]];float3 world_pos;float3 local_pos;float3 world_normal;float2 uv;float4 vert_color;float4 inst_color;float4 material;float4 shadow_pos;};
constexpr sampler tsmp(coord::normalized,address::repeat,filter::linear,mip_filter::linear);
static inline float hash21(float2 p){float3 p3=fract(float3(p.xyx)*0.1031);p3+=dot(p3,p3.yzx+33.33);return fract((p3.x+p3.y)*p3.z);}
static inline float hash31(float3 p){p=fract(p*0.1031);p+=dot(p,p.zyx+31.32);return fract((p.x+p.y)*p.z);}
static inline float3 hash33(float3 p){p=fract(p*float3(0.1031,0.1030,0.0973));p+=dot(p,p.yxz+33.33);return fract((p.xxy+p.yxx)*p.zyx);}
static inline float noise3(float3 p){float3 i=floor(p),f=fract(p),u=f*f*(3.0-2.0*f);float nx00=mix(hash31(i+float3(0,0,0)),hash31(i+float3(1,0,0)),u.x);float nx10=mix(hash31(i+float3(0,1,0)),hash31(i+float3(1,1,0)),u.x);float nx01=mix(hash31(i+float3(0,0,1)),hash31(i+float3(1,0,1)),u.x);float nx11=mix(hash31(i+float3(0,1,1)),hash31(i+float3(1,1,1)),u.x);return mix(mix(nx00,nx10,u.y),mix(nx01,nx11,u.y),u.z);}
static inline float2 box_uv(float3 p,float3 N){float3 a=abs(N);return(a.y>0.5)?p.xz:((a.x>0.5)?p.yz:p.xy);}
static inline float4 tri_samp(texture2d<float> tx,float3 p,float3 N,float s){float3 w=abs(N);w*=w;w*=w;w/=max(w.x+w.y+w.z,1e-4);return tx.sample(tsmp,p.yz*s)*w.x+tx.sample(tsmp,p.xz*s)*w.y+tx.sample(tsmp,p.xy*s)*w.z;}
static inline float3 tri_norm(texture2d<float> dt,float3 p,float3 N,float s,float str){float3 w=abs(N);w*=w;w*=w;w/=max(w.x+w.y+w.z,1e-4);float2 tx=dt.sample(tsmp,p.yz*s).rg*2.0-1.0;float2 ty=dt.sample(tsmp,p.xz*s).rg*2.0-1.0;float2 tz=dt.sample(tsmp,p.xy*s).rg*2.0-1.0;return normalize(N+(float3(0,tx.y,tx.x)*w.x+float3(ty.x,0,ty.y)*w.y+float3(tz.x,tz.y,0)*w.z)*str);}
static inline float3 dom_norm(texture2d<float> dt,float3 p,float3 N,float s,float str){float3 a=abs(N);float2 d=dt.sample(tsmp,box_uv(p,N)*s).rg*2.0-1.0;float3 off=(a.y>0.5)?float3(d.x,0,d.y):((a.x>0.5)?float3(0,d.y,d.x):float3(d.x,d.y,0));return normalize(N+off*str);}
static inline float hblend(float m,float ha,float hb,float dp){float ma=ha*0.72+(1.0-m)*1.28,mb=hb*0.72+m*1.28;float mx=max(ma,mb)-dp;float wa=max(ma-mx,0.0),wb=max(mb-mx,0.0);return wb/max(wa+wb,1e-4);}
static inline float4 sample_ground_2scale(texture2d<float> gt,float2 xz,float dist){float4 g0=gt.sample(tsmp,xz*0.26);float2 rxz=float2(xz.x*0.80-xz.y*0.60,xz.x*0.60+xz.y*0.80);float4 g1=gt.sample(tsmp,rxz*0.068);float2 n0=g0.rg*2.0-1.0;float2 n1r=g1.rg*2.0-1.0;float2 n1=float2(n1r.x*0.80+n1r.y*0.60,-n1r.x*0.60+n1r.y*0.80);float df=smoothstep(12.0,72.0,dist);float w=mix(0.28,1.0,df);float2 nb=mix(n0,n1,w);float hb=mix(g0.b,g1.b,w),ab=mix(g0.a,g1.a,w);float mf=1.0-smoothstep(5.0,24.0,dist);if(mf>0.01){float4 gm=gt.sample(tsmp,xz*1.12);float2 nm=gm.rg*2.0-1.0;nb=mix(nb,nb*0.62+nm*0.68,mf*0.72);hb=mix(hb,hb*0.65+gm.b*0.35,mf*0.65);ab=mix(ab,ab*0.58+gm.a*0.42,mf*0.78);}return float4(nb,hb,ab);}
static inline float3x3 cofactor3x3(float4x4 m){float3 c0=m[0].xyz,c1=m[1].xyz,c2=m[2].xyz;return float3x3(cross(c1,c2),cross(c2,c0),cross(c0,c1));}
static inline float3 to_linear(float3 c){return pow(max(c,float3(0.0)),float3(2.2));}
vertex float4 vs_shadow(const device VertexIn* verts [[buffer(0)]],const device GpuInstance* insts [[buffer(1)]],constant FrameUniforms& u [[buffer(2)]],uint vid [[vertex_id]],uint iid [[instance_id]]){return u.shadow_vp*(insts[iid].model*float4(float3(verts[vid].position),1.0));}
vertex FullscreenOut vs_fullscreen(uint vid [[vertex_id]]){FullscreenOut o;if(vid==0){o.position=float4(-1,1,0,1);o.uv=float2(0,0);}else if(vid==1){o.position=float4(-1,-3,0,1);o.uv=float2(0,2);}else{o.position=float4(3,1,0,1);o.uv=float2(2,0);}return o;}
static inline float3 eval_star_layer(float3 dir,float scale,float density,float time){float3 p=dir*scale,cell=floor(p),f=fract(p)-0.5,rnd=hash33(cell);float exist=step(density,rnd.z);float d=length(f-(rnd-0.5)*0.68);float core=exp(-d*d*88.0)*exist;float tw=0.84+0.16*sin(time*(2.5+rnd.x*5.0)+rnd.y*40.0);float lum=pow(rnd.x,2.0)*5.2+0.42;return mix(float3(0.45,0.74,1.0),float3(1.0,0.76,0.48),rnd.y)*(core*lum*tw);}
static inline float3 compute_atmo_sky(float3 rd,float3 sd,float3 sc,float alt,float3 bz,float3 bh){float st=smoothstep(900.0,2750.0,alt),ht=smoothstep(200.0,1600.0,alt);float hy=-0.02-0.14*smoothstep(250.0,3200.0,alt);float el=saturate((rd.y-hy)/max(1.0-hy,0.15));float sdot=max(dot(rd,sd),0.0),sh=pow(sdot,3.0);float3 zen=mix(bz,bz*0.16,ht);float3 warm_h=mix(bh*1.32,sc*0.78,0.56);float3 hor=mix(bh,warm_h,0.18+0.72*sh);float3 sky=mix(hor,zen,pow(el,0.44));if(rd.y<hy){sky=mix(hor,mix(bh*0.32,bz*0.38,ht),saturate((hy-rd.y)*5.5));}sky+=sc*(pow(sdot,10.0)*0.28+pow(sdot,92.0)*0.92)*(1.0-0.65*st);float lb=exp(-pow((rd.y-hy)*14.0,2.0));float lv=smoothstep(600.0,1800.0,alt)*(1.0-smoothstep(2600.0,3900.0,alt));return sky*(1.0-st)+mix(float3(0.08,0.54,1.40),bh*2.2,0.34)*lb*lv*(0.45+0.55*sh);}
static inline float3 weather_fog_col(int wk,float3 bh){if(wk==1)return mix(bh,float3(0.14,0.19,0.28),0.74);if(wk==2)return float3(0.58,0.66,0.78);if(wk==3)return float3(0.56,0.36,0.18);if(wk==4)return float3(0.24,0.12,0.10);return bh;}
static inline float3 apply_aerial_fog(float3 col,float3 wp,float3 ce,float ca,float dist,float3 Ls,float3 sc,constant FrameUniforms& u){float af=1.0-smoothstep(650.0,1550.0,ca);if(af<=0.005)return col;int wk=int(round(u.w_params.x));float wi=u.w_params.y;float3 wcol=weather_fog_col(wk,u.b_hor.rgb);float fst=mix(145.0,22.0,wi);float frt=0.00034*u.b_zen.w*(1.0+wi*(wk==3?6.5:(wk==2?5.2:2.8)));float ft=(1.0-exp(-max(dist-fst,0.0)*frt))*af*mix(0.86,0.94,wi);float sa=pow(max(dot(normalize(wp-ce),Ls),0.0),4.0);float3 fc=mix(mix(u.b_hor.rgb,mix(u.b_hor.rgb,sc*0.72,0.55),0.20+0.62*sa),wcol,wi*0.86);return mix(col,fc,ft);}
fragment float4 fs_sky(FullscreenOut in [[stage_in]],constant FrameUniforms& u [[buffer(0)]],texture2d<float> ntex [[texture(0)]],texture2d<float> dtex [[texture(1)]]){
float2 ndc=float2(in.uv.x*2.0-1.0,1.0-in.uv.y*2.0);
float3 rd=normalize(u.camera_fwd.xyz+ndc.x*u.camera_right.w*u.camera_right.xyz+ndc.y*u.camera_up.w*u.camera_up.xyz);
float alt=u.camera_pos.w;float3 sd=normalize(u.sun_dir.xyz),sc=to_linear(u.sun_color.rgb);float t=u.sun_color.w;
float st=smoothstep(900.0,2750.0,alt),sv=smoothstep(750.0,2400.0,alt);
float3 col=compute_atmo_sky(rd,sd,sc,alt,u.b_zen.rgb,u.b_hor.rgb);
int wk=int(round(u.w_params.x));float wi=u.w_params.y,wl=u.w_params.z;float sdot=max(dot(rd,sd),0.0);
if(rd.y>0.03&&st<0.88){float2 cp=rd.xz/(rd.y+0.18);float w1=ntex.sample(tsmp,cp*0.18+float2(t*0.0022,t*0.0009)).r;float w2=dtex.sample(tsmp,cp*0.38-float2(t*0.0014,t*0.0018)).a;float cm=smoothstep(0.45,0.82,w1*0.66+w2*0.40)*smoothstep(0.03,0.22,rd.y)*(1.0-st*1.12)*(1.0-wi*0.65);float3 ccol=mix(u.b_hor.rgb*1.10+float3(0.08,0.10,0.14),sc*1.15,0.42+0.58*pow(sdot,2.0));col=mix(col,ccol,cm*0.32);}
float3 sbg=float3(0.0010,0.0018,0.0052);
if(sv>0.005){float gd=dot(rd,normalize(float3(0.32,0.80,-0.50)));float band=exp(-gd*gd*11.0);float2 nuv=float2(atan2(rd.z,rd.x)*0.159155,rd.y*0.5+0.5);float nn=ntex.sample(tsmp,nuv*float2(2.6,1.8)+float2(0.1,0.3)).r,nd=ntex.sample(tsmp,nuv*float2(5.2,3.6)-float2(0.2,0.1)).b;float3 neb=mix(float3(0.008,0.024,0.072),float3(0.048,0.018,0.068),nd)*band*smoothstep(0.28,0.82,nn)*1.35;float3 stars=eval_star_layer(rd,130.0,0.946,t)+eval_star_layer(rd,245.0,0.958,t)*0.72+eval_star_layer(rd,390.0,0.968,t)*0.45;col+=(sbg+neb)*st+stars*(sv*mix(saturate(rd.y*2.5+0.15),1.0,st));}else{col+=sbg*st;}
col+=sc*(smoothstep(0.9989,0.9996,sdot)*18.0+pow(sdot,320.0)*2.6+pow(sdot,28.0)*0.24*st)*(1.0-wi*0.74);
if(wi>0.01){float3 wc=weather_fog_col(wk,u.b_hor.rgb);float3 ov=mix(wc*0.38,wc*1.06,pow(1.0-saturate(rd.y),1.6));col=mix(col,ov,wi*0.68);}
if(wl>0.01){float3 lc=mix(float3(0.68,0.84,1.20),float3(1.20,0.52,0.22),step(3.5,u.w_params.x));col+=lc*wl*(0.24+0.55*saturate(rd.y+0.15));}
return float4(col,1.0);}
vertex SceneOut vs_scene(const device VertexIn* verts [[buffer(0)]],const device GpuInstance* insts [[buffer(1)]],constant FrameUniforms& u [[buffer(2)]],uint vid [[vertex_id]],uint iid [[instance_id]]){VertexIn v=verts[vid];GpuInstance inst=insts[iid];float3 lp=float3(v.position),ln=float3(v.normal);bool is_g=(inst.material.w>15.5&&inst.material.w<16.5);float slod=1.0;if(is_g){float3 base=inst.model[3].xyz;float gd=length(base-u.camera_pos.xyz);float keep=1.0-smoothstep(42.0,max(u.wind_params.w,48.0),gd);float rk=inst.material.x*0.84;slod=smoothstep(rk,rk+0.16,keep);if(slod<=0.002){SceneOut o;o.position=float4(0,0,-2,1);o.world_pos=base;o.local_pos=float3(0);o.world_normal=float3(0,1,0);o.uv=float2(0);o.vert_color=float4(0);o.inst_color=float4(0);o.material=inst.material;o.shadow_pos=float4(0);return o;}lp.y*=slod;lp.xz*=mix(0.65,1.0,slod);}float4 wp=inst.model*float4(lp,1.0);if(is_g){float3 base=inst.model[3].xyz;float flex=saturate(v.uv.y)*inst.material.y;float bend=flex*flex*slod;if(bend>0.001){float t=u.sun_color.w;float2 wd=u.wind_params.xy;float wl2=dot(wd,wd);wd=(wl2>1e-4)?(wd*rsqrt(wl2)):float2(0.78,0.62);float2 wp2=float2(-wd.y,wd.x);float wspd=u.wind_params.z;float ph=dot(base.xz,wd)*0.14-t*(1.45+wspd*0.18);float gst=sin(ph)*0.55+sin(ph*2.13+base.x*0.27-base.z*0.19)*0.30+0.32;float amp=(0.08+wspd*0.015)*bend;float flt=sin(t*2.9+base.x*1.37+base.z*0.91)*amp*0.34;float2 d_xz=wd*(gst*amp)+wp2*flt;for(int k=0;k<4;++k){float4 ps=u.grass_pushers[k];if(ps.w<=0.01)continue;if(abs(base.y-ps.y)>3.5)continue;float2 dv=wp.xz-ps.xz;float d2=dot(dv,dv);if(d2<ps.w*ps.w){float dl=sqrt(max(d2,1e-4));float pf=saturate(1.0-dl/ps.w);pf=pf*pf*bend;d_xz+=(dv/dl)*(pf*0.85);wp.y-=pf*0.42;}}wp.xz+=d_xz;wp.y-=min(dot(d_xz,d_xz)*0.32,0.28*bend);}}float3 wn=cofactor3x3(inst.model)*ln;float wl=length(wn);wn=(wl>1e-5)?(wn/wl):float3(0,1,0);float3 os=float3(length(inst.model[0].xyz),length(inst.model[1].xyz),length(inst.model[2].xyz));SceneOut o;o.position=u.view_proj*wp;o.world_pos=wp.xyz;o.local_pos=is_g?float3(slod,0,0):(lp*os);o.world_normal=wn;o.uv=float2(v.uv);o.vert_color=float4(v.color);o.inst_color=inst.color;o.material=inst.material;o.shadow_pos=u.shadow_vp*wp;return o;}
static inline float sample_shadow_pcf(depth2d<float> stex,float4 sp,float2 px,float3 N,float3 L,float sf){
if(sf<=0.01)return 1.0;
float3 pr=sp.xyz/max(sp.w,1e-5);float2 uv=float2(pr.x*0.5+0.5,0.5-pr.y*0.5);
if(uv.x<0.01||uv.x>0.99||uv.y<0.01||uv.y>0.99||pr.z<=0.0||pr.z>=1.0)return 1.0;
float2 ed=min(uv,1.0-uv);float bf=smoothstep(0.01,0.08,min(ed.x,ed.y));
float bias=0.00055+0.0018*(1.0-max(dot(N,L),0.0));float ref=saturate(pr.z-bias);
float ang=fract(52.9829189*fract(dot(px,float2(0.06711056,0.00583715))))*6.2831853;
constexpr sampler ss(coord::normalized,address::clamp_to_edge,filter::linear,compare_func::less_equal);
float acc=0.0;float rad=2.10/2048.0;
for(int i=0;i<12;++i){float fi=float(i);float rr=sqrt((fi+0.5)*(1.0/12.0))*rad;float th=fi*2.39996323+ang;acc+=stex.sample_compare(ss,uv+float2(cos(th),sin(th))*rr,ref);}
return mix(1.0,acc*(1.0/12.0),sf*bf);}
static inline float3 eval_pbr_light(float3 N,float3 V,float3 L,float3 rad,float3 alb,float met,float rgh,float cc){
float nl=max(dot(N,L),0.0);if(nl<=0.0001)return float3(0.0);
float nv=max(dot(N,V),0.001);float3 H=normalize(V+L);float nh=max(dot(N,H),0.0),hv=max(dot(H,V),0.0);
float a=max(rgh*rgh,0.038),a2=a*a;float dn=nh*nh*(a2-1.0)+1.0;float D=a2/(3.14159265*dn*dn+1e-5);
float k=rgh+1.0;k=(k*k)*0.125;float G=(nv/(nv*(1.0-k)+k))*(nl/(nl*(1.0-k)+k));
float3 F0=mix(float3(0.04),alb,met);float3 F=F0+(1.0-F0)*pow(1.0-hv,5.0);
float3 res=(1.0-F)*(1.0-met)*alb*0.31830988+(D*G*F)/(4.0*nv*nl+0.001);
if(cc>0.01){float ca2=0.015;float cdn=nh*nh*(ca2-1.0)+1.0;float Dc=ca2/(3.14159265*cdn*cdn+1e-5);float Fc=(0.04+0.96*pow(1.0-hv,5.0))*cc;res=res*(1.0-Fc*0.35)+float3(Dc*Fc*0.24);}
return res*rad*nl;}
fragment float4 fs_opaque(SceneOut in [[stage_in]],bool ff [[front_facing]],constant FrameUniforms& u [[buffer(0)]],const device PointLight* lights [[buffer(1)]],depth2d<float> shadow_tex [[texture(0)]],texture2d<float> ntex [[texture(1)]],texture2d<float> dtex [[texture(2)]],texture2d<float> gtex [[texture(3)]]){
int did=int(round(in.material.w));
float3 N=normalize(in.world_normal);if(!ff&&did!=16)N=-N;
float3 ce=u.camera_pos.xyz;float ca=u.camera_pos.w;float3 tc=ce-in.world_pos;float dist=length(tc);float3 V=tc/max(dist,1e-4);
float3 Ls=normalize(u.sun_dir.xyz),sc=to_linear(u.sun_color.rgb);float t=u.sun_color.w;
float3 alb=to_linear(in.vert_color.rgb*in.inst_color.rgb);float met=saturate(in.material.x),rgh=clamp(in.material.y,0.06,0.98);
float ve=(in.vert_color.a<0.99)?(1.0-in.vert_color.a)*4.0:0.0;float em=max(in.material.z,0.0)+ve;
float3 x_em=float3(0.0);float ao=1.0;float cc=0.0;float g_sss=0.0;
float3 wp=in.world_pos,lp=in.local_pos;float3 pN=normalize(wp-float3(0.0,-12060.0,0.0));
if(did==0){
float4 nv=ntex.sample(tsmp,box_uv(lp,N)*0.65);alb=saturate(alb*(0.90+0.20*nv.b));rgh=clamp(rgh+(nv.r-0.5)*0.16,0.12,0.94);ao=0.88+0.12*nv.g;
}else if(did==1){
float rr=length(wp.xz);float apron=smoothstep(1250.0,2600.0,rr);
float3 pl=to_linear(u.b_pol.rgb);
float is_conc=saturate(in.uv.x)*(1.0-apron);float wet_sh=saturate(in.uv.y)*(1.0-apron);
float bw=u.b_hor.w;float slope=1.0-saturate(N.y);
float2 rxz=float2(wp.x*0.80-wp.z*0.60,wp.x*0.60+wp.z*0.80);
float4 nm=ntex.sample(tsmp,wp.xz*0.0058),nm2=ntex.sample(tsmp,rxz*0.0155);
float mac=mix(nm.r,nm2.r,0.45);
float4 nd=ntex.sample(tsmp,wp.xz*0.036),nf=ntex.sample(tsmp,rxz*0.14);
float4 gd=(apron<0.98)?sample_ground_2scale(gtex,wp.xz,dist):float4(0,0,0.5,0.5);
float ffade=1.0-smoothstep(65.0,260.0,dist);
float ga=mix(0.5,gd.w,0.48+0.52*ffade);float gh=gd.z;
float4 tr=(apron<0.98)?tri_samp(ntex,wp,N,0.052):nm;
float4 tg=(apron<0.98)?tri_samp(gtex,wp,N,0.15):float4(0.5,0.5,0.5,0.5);
float strata=(apron<0.98)?tri_samp(dtex,wp*float3(0.28,2.2,0.28),N,0.06).a:0.5;
float rock_h=clamp(tr.g*0.48+tg.b*0.34+strata*0.24,0.0,1.0);
float3 nat=alb;float nrgh=0.86;float nao=1.0;float ncc=0.0;float3 bdust=pl;
if(bw<0.04){
float rm0=smoothstep(0.12,0.42,slope+(mac-0.5)*0.16);
float rock_m=hblend(rm0,gh,rock_h,0.20);
float peb=smoothstep(0.66,0.88,gh);
float rip=0.5+0.5*sin(wp.x*1.15+wp.z*0.42+nd.r*4.6);
float scree=smoothstep(0.06,0.22,slope)*(1.0-smoothstep(0.28,0.52,slope));
float3 sand=alb*(0.80+0.34*mac)*(0.74+0.52*ga)*(0.94+0.12*rip*ffade);
sand=mix(sand,sand*float3(0.72,0.62,0.54),peb*0.46*ffade);
float3 cliff=alb*(0.48+0.88*strata)*(0.46+0.52*tr.g)*(0.76+0.44*tg.a);
nat=mix(sand,cliff,rock_m)*(1.0-scree*0.18*(1.0-gh*0.5));
nrgh=mix(0.88-peb*0.14,0.72,rock_m)+(ga-0.5)*0.18;nao=mix(0.76+0.24*gh,0.54+0.46*tr.a*(0.5+0.5*tg.b),rock_m);
}else if(bw<0.115){
float rm0=smoothstep(0.14,0.40,slope+(nd.r-0.5)*0.14);
float rock_m=hblend(rm0,gh*0.85,rock_h,0.18);
float moss=smoothstep(0.28,0.76,mac*0.62+nm2.g*0.38);
float3 turf=mix(alb*float3(0.62,0.82,0.54),alb*float3(1.14,1.02,0.64),moss)*(0.72+0.54*ga);
float sm0=smoothstep(0.50,0.82,nm2.r*0.55+nd.r*0.45+slope*0.55);
float soil_m=hblend(sm0,gh,1.0-gh,0.22);
float3 soil=mix(to_linear(float3(0.22,0.16,0.11)),to_linear(float3(0.42,0.40,0.36)),smoothstep(0.66,0.88,gh))*(0.70+0.56*ga);
float3 gcol=mix(turf,soil,soil_m*0.62);
float3 lime=to_linear(float3(0.44,0.43,0.39))*(0.52+0.72*strata)*(0.62+0.50*tg.a);
nat=mix(gcol,lime,rock_m);
nrgh=mix(0.88+(ga-0.5)*0.16,0.70+(tg.b-0.5)*0.18,rock_m);
nao=mix(0.76+0.24*gh,0.54+0.46*tr.a*(0.5+0.5*tg.b),rock_m);bdust=to_linear(float3(0.26,0.34,0.20));
}else if(bw<0.25){
float sas=0.5+0.5*sin(wp.x*0.24+wp.z*0.09+mac*5.6+nd.r*2.2);
float drf=0.5+0.5*sin(wp.x*0.95+wp.z*0.38+nd.g*4.0);
float snow_h=clamp(sas*0.45+drf*0.18+gh*0.42,0.0,1.0);
float rm0=smoothstep(0.16,0.42,slope+(nd.r-0.5)*0.15);
float rock_m=hblend(rm0,snow_h,rock_h,0.16);
float3 snow=mix(alb*float3(0.82,0.90,1.06),alb*float3(1.06,1.07,1.09),sas*0.52+ga*0.36+drf*0.12)*(0.88+0.22*ga);
float3 slate=to_linear(float3(0.22,0.29,0.39))*(0.54+0.70*strata)*(0.62+0.48*tg.a);
nat=mix(snow,slate,rock_m);
float gl=step(0.78,gd.w)*step(0.56,nf.b)*(1.0-rock_m)*pow(max(dot(reflect(-V,N),Ls),0.0),36.0);
x_em+=sc*gl*1.35;nrgh=mix(0.46+(1.0-ga)*0.26,0.66,rock_m);ncc=(1.0-rock_m)*0.34;
nao=mix(0.82+0.18*snow_h,0.54+0.46*tr.a,rock_m);
}else if(bw<0.65){
float rm0=smoothstep(0.15,0.42,slope+(mac-0.5)*0.16);
float rock_m=hblend(rm0,gh,rock_h,0.18);
float2 swp=wp.xz*0.042+(nm.rg-0.5)*0.10;
float scrack=1.0-smoothstep(0.0,0.14,ntex.sample(tsmp,swp).a);
float3 salt=alb*(0.84+0.26*mac)*(1.0-scrack*0.34)*(0.80+0.38*ga);
float3 canyon=alb*(0.48+0.78*strata)*(0.60+0.50*tg.a);
nat=mix(salt,canyon,rock_m);
nrgh=mix(0.64-scrack*0.16+(ga-0.5)*0.18,0.76,rock_m);ncc=(1.0-rock_m)*0.24;
nao=mix(clamp(0.86+0.14*gh-scrack*0.32,0.3,1.0),0.56+0.44*tr.a,rock_m);
}else{
float rm0=smoothstep(0.14,0.40,slope+(mac-0.5)*0.12);
float rock_m=hblend(rm0,gh,rock_h,0.18);
float crack=1.0-smoothstep(0.02,0.16,ntex.sample(tsmp,wp.xz*0.048+(nm.rg-0.5)*0.12).a);
float3 ash=alb*(0.58+0.68*ga)*(0.80+0.34*mac);
float3 bas=alb*(0.44+0.50*tr.g)*(0.58+0.56*strata)*(0.72+0.46*tg.a)*(1.0-crack*0.38);
nat=mix(ash,bas*0.72,rock_m);
float emb=crack*smoothstep(0.24,0.50,slope)*smoothstep(0.36,0.68,mac)*(1.0-is_conc)*(1.0-apron)*(0.78+0.22*sin(t*2.1+mac*10.0));
x_em+=mix(float3(1.6,0.22,0.02),float3(3.4,1.15,0.12),crack)*emb;
nrgh=mix(0.90+(ga-0.5)*0.14,0.56+(tg.b-0.5)*0.18,rock_m);nao=mix(0.76+0.24*gh,0.48+0.52*tr.a,rock_m);
}
float2 ccell=floor(wp.xz*0.25),cf=fract(wp.xz*0.25)-0.5,cg=abs(cf);
float cedge=max(cg.x,cg.y);float cse=smoothstep(0.464,0.493,cedge);
float cbev=smoothstep(0.425,0.466,cedge)*(1.0-cse);
float ctile=(hash21(ccell)-0.5)*0.18;float cgrit=(ga-0.5)*0.22+(nd.r-0.5)*0.10;
float dustm=hblend(smoothstep(0.44,0.86,nd.g*0.60+cbev*0.55),gh,0.55,0.22)*0.28;
float scuff=smoothstep(0.52,0.88,nm.g*0.5+nd.b*0.5)*0.16;
float3 conc=mix(saturate(alb*(0.96+ctile-cse*0.52-scuff+cgrit)+cbev*0.03),bdust*0.86,dustm);
float crgh=clamp(0.68+cse*0.22+scuff*0.30+dustm*0.26+(nm.r-0.5)*0.18-(ga-0.5)*0.20,0.34,0.95);
alb=mix(nat,conc,is_conc);rgh=clamp(mix(nrgh,crgh,is_conc)+u.b_pol.w,0.24,0.96);
ao=mix(nao,clamp(0.88+0.12*gh-cse*0.44-scuff*0.24,0.2,1.0),is_conc);cc=mix(ncc,0.10*(1.0-cse)*(1.0-dustm),is_conc);
if(wet_sh>0.01&&bw<0.65){alb*=1.0-wet_sh*0.34;rgh=mix(rgh,0.18,wet_sh*0.78);cc=max(cc,wet_sh*0.70);}
float halt=smoothstep(900.0,2200.0,ca);
alb=mix(alb,max(alb,pl*(0.76+0.32*mac)),halt*smoothstep(650.0,1750.0,rr)*0.76);
alb=mix(alb,pl*(0.86+0.28*mac),smoothstep(1800.0,5200.0,rr)*0.80);
ao=mix(ao,1.0,apron);
if(apron<0.96){
float gns=mix(0.56,0.24,is_conc)*(0.45+0.55*ffade)*(1.0-apron);
float2 cbv=(cg.x>cg.y?float2(sign(cf.x),0.0):float2(0.0,sign(cf.y)))*(cbev*0.28*is_conc);
float3 g_n=normalize(N+float3(gd.x*gns+cbv.x,0.0,gd.y*gns+cbv.y));
float3 t_n=tri_norm(gtex,wp,tri_norm(dtex,wp,N,0.065,0.26*(1.0-apron)),0.16,(0.48+0.38*slope)*(1.0-apron));
float sw=smoothstep(0.16,0.44,slope)*(1.0-is_conc);
N=normalize(mix(mix(g_n,t_n,sw),pN,apron));
}else{N=pN;}
}else if(did==2||did==15){
float is_arm=(did==15)?1.0:0.0;float psc=mix(0.30,1.45,is_arm);
float2 uv=box_uv(lp,N)*psc,fu=fract(uv),fc=fu-0.5,gp=abs(fc);
float edge=max(gp.x,gp.y);float seam=smoothstep(0.468,0.494,edge);float bevel=smoothstep(0.436,0.470,edge)*(1.0-seam);
float2 cdist=min(abs(fu-float2(0.08)),abs(fu-float2(0.92)));
float rdot=(1.0-smoothstep(0.012,0.026,length(cdist)))*(1.0-seam)*(1.0-is_arm*0.4);
float pt=(hash21(floor(uv)+floor(dot(lp,N)*psc))-0.5)*mix(0.12,0.07,is_arm);
float4 dtv=dtex.sample(tsmp,uv*1.15);float4 gtv=gtex.sample(tsmp,uv*1.65);float4 nv=ntex.sample(tsmp,uv*0.85);
float streak=smoothstep(0.48,0.90,dtex.sample(tsmp,float2(lp.x*0.35,lp.y*0.09)).a)*(1.0-abs(N.y))*0.12*(1.0-is_arm);
float wear=bevel*smoothstep(0.48,0.82,nv.b)*0.26;
float base_ao=mix(1.0,smoothstep(0.0,1.35,abs(lp.y))*0.26+0.74,1.0-abs(N.y));
alb=saturate(alb*(1.0+pt)*(1.0-seam*0.38-rdot*0.30-streak)+wear*mix(float3(0.30),float3(0.50),met)*0.32);
alb*=0.90+0.14*dtv.a+0.06*(gtv.a-0.5);
rgh=clamp(rgh+seam*0.24-wear*0.20+(dtv.a-0.5)*0.16+(gtv.a-0.5)*0.08+streak*0.20,0.12,0.92);
ao=(1.0-seam*0.30-rdot*0.18)*base_ao*(0.86+0.14*dtv.b);
cc=mix(0.12,0.62,is_arm)*(1.0-seam*0.8);
float2 bv2=(gp.x>gp.y?float2(sign(fc.x),0.0):float2(0.0,sign(fc.y)))*(bevel*mix(0.16,0.10,is_arm));
float2 mn2=(dtv.rg*2.0-1.0)*mix(0.055,0.04,is_arm)+(gtv.rg*2.0-1.0)*mix(0.045,0.025,is_arm)+bv2;
float3 aN=abs(N);float3 b_off=(aN.y>0.5)?float3(mn2.x,0,mn2.y):((aN.x>0.5)?float3(0,mn2.y,mn2.x):float3(mn2.x,mn2.y,0));
N=normalize(N+b_off);
}else if(did==3){
float scan=0.86+0.14*sin(wp.y*4.5-t*11.0);
em=max(em,2.2)*scan;x_em+=alb*(1.2+1.5*pow(1.0-max(dot(N,V),0.0),2.2));
}else if(did==4){
float daa=1.0-smoothstep(900.0,2600.0,dist);
float3 mg=abs(fract(lp*0.036)-0.5),sg=abs(fract(lp*0.14)-0.5);
float ms=smoothstep(0.464,0.495,max(mg.x,mg.z))*(0.45+0.55*daa);
float ss=smoothstep(0.472,0.496,max(sg.x,sg.z))*0.45*daa;
float pv=(hash31(floor(lp*0.036))-0.5)*0.16;float flk=smoothstep(0.55,0.85,1.0-abs(N.y));
float tr=(1.0-smoothstep(3.0,10.0,abs(lp.y)))*flk;float4 dt=dtex.sample(tsmp,box_uv(lp,N)*0.08);
alb=saturate(alb*(1.0+pv)*(0.90+0.16*dt.a)*(1.0-ms*0.38-ss*0.20-tr*0.44));
ao=(1.0-ms*0.32-ss*0.16-tr*0.34)*(0.86+0.14*dt.b);rgh=clamp(rgh+ms*0.18+(dt.a-0.5)*0.16,0.18,0.88);cc=0.22*(1.0-ms);
N=dom_norm(dtex,lp,N,0.09,0.10*daa);
float db=exp(-pow((abs(lp.y)-6.0)*0.28,2.0))+0.65*exp(-pow((lp.y-22.0)*0.32,2.0));
float ds=smoothstep(0.36,0.48,0.5-abs(fract(lp.y*0.22)-0.5));
float wid=hash31(floor(float3(lp.x*0.16,lp.y*0.22,lp.z*0.16)));
float dz=smoothstep(0.18,0.30,fract(lp.z*0.16))*(1.0-smoothstep(0.74,0.86,fract(lp.z*0.16)));
float dx=smoothstep(0.18,0.30,fract(lp.x*0.16))*(1.0-smoothstep(0.74,0.86,fract(lp.x*0.16)));
float wm=flk*saturate(db)*ds*step(0.72,wid)*max(dz,dx)*(0.35+0.65*daa);
x_em+=mix(float3(1.0,0.74,0.34),float3(0.32,0.86,1.0),step(0.88,wid))*wm*1.85;
}else if(did==6){
float3 dir=normalize(lp);float4 cn=tri_samp(ntex,dir,dir,2.4),dn=tri_samp(ntex,dir+float3(0.2,0.1,0.3),dir,7.2);
float pole_des=smoothstep(0.76,0.94,dir.y);float ct=u.b_ocn.w;
float coast=cn.r+(dn.b-0.48)*0.34+pole_des*0.32;
float lm=smoothstep(ct-0.02,ct+0.02,coast),shw=smoothstep(ct-0.09,ct-0.015,coast)*(1.0-lm);
float3 oc0=u.b_ocn.rgb;float3 oc=mix(oc0*0.65,oc0*2.8+float3(0.01,0.06,0.09),shw*0.92+dn.g*0.18);
float3 hi=alb*(0.58+0.62*dn.b)*(0.78+0.34*cn.g);float3 surf=mix(oc,hi,lm);
surf=mix(surf,to_linear(u.b_pol.rgb)*(0.66+0.54*dn.b)*(0.86+0.24*cn.g),pole_des*0.78);
float3 cp=dir+float3(t*0.0020,0,-t*0.0013);
float cw1=tri_samp(ntex,cp,dir,2.9).r,cw2=tri_samp(ntex,cp*1.9+float3(0.3,0.2,0.1),dir,5.0).b;
float cld=smoothstep(0.46,0.78,cw1*0.58+cw2*0.44)*(1.0-pole_des*0.62);
float csh=smoothstep(0.46,0.78,tri_samp(ntex,cp-Ls*0.022,dir,2.9).r*0.58+0.20)*(1.0-pole_des*0.62);
surf*=1.0-csh*(1.0-cld)*0.40;surf=mix(surf,float3(0.94,0.96,1.0),cld*0.74);
float3 pnorm=tri_norm(dtex,dir,N,6.8,0.58*lm*(1.0-cld));
float nl=dot(pnorm,Ls),day=smoothstep(-0.18,0.28,nl),sun_set=exp(-pow((nl-0.02)*7.5,2.0));
float ospec=pow(max(dot(N,normalize(V+Ls)),0.0),64.0)*(1.0-lm)*(1.0-cld)*day*1.05;
float nv=max(dot(N,V),0.0);float rim=pow(1.0-nv,4.6)*(1.0-smoothstep(0.03,0.48,nv));
float llit=smoothstep(-0.22,0.35,nl);
float3 rlimb=mix(float3(0.06,0.52,2.10),u.b_hor.rgb*2.8,0.30)*rim*(0.24+2.15*llit);
float3 slimb=float3(1.10,0.30,0.06)*sun_set*(0.10+0.48*rim);
float3 lav=oc0*(1.0-lm)*(1.0-cld)*smoothstep(0.7,0.95,u.b_hor.w)*1.35;
return float4(surf*(sc*max(nl,0.0)*2.15+float3(0.012,0.024,0.055))+sc*ospec+rlimb+slimb+lav,1.0);
}else if(did==8){
float2 u1=wp.xz*0.028+float2(t*0.016,t*0.010),u2=wp.xz*0.072-float2(t*0.012,-t*0.018),u3=wp.xz*0.0085+float2(t*0.005,-t*0.004);
float2 w1=dtex.sample(tsmp,u1).rg*2.0-1.0,w2=dtex.sample(tsmp,u2).rg*2.0-1.0;float nm=ntex.sample(tsmp,u3).r;float foam=ntex.sample(tsmp,u2*1.3).b;
N=normalize(float3((w1.x+w2.x*0.60)*0.19,1.0,(w1.y+w2.y*0.60)*0.19));
float nv=max(dot(N,V),0.0);float fres=0.02+0.98*pow(1.0-nv,4.2);
float3 R=reflect(-V,N);float3 sky_r=compute_atmo_sky(normalize(float3(R.x,max(R.y,0.03),R.z)),Ls,sc,ca,u.b_zen.rgb,u.b_hor.rgb);
float3 deep=to_linear(float3(0.018,0.11,0.20)),shal=to_linear(float3(0.06,0.30,0.36));
alb=mix(deep,shal,nm*0.65+0.35*(1.0-nv));
float nh=max(dot(N,normalize(V+Ls)),0.0);
float glint=pow(nh,420.0)*3.8+pow(nh,72.0)*0.22;
float fcr=smoothstep(0.76,0.92,foam*nm*1.35)*0.22;
float3 col=mix(alb*(sc*0.52+u.b_zen.rgb*0.72+u.b_hor.rgb*0.32),sky_r*0.76,fres*0.82)+sc*glint+float3(0.70,0.82,0.90)*fcr;
return float4(apply_aerial_fog(col,wp,ce,ca,dist,Ls,sc,u),1.0);
}else if(did==9){
float4 n1=ntex.sample(tsmp,wp.xz*0.032),n2=ntex.sample(tsmp,wp.xz*0.14);
float cr=1.0-smoothstep(0.0,0.12,n1.a);float frost=smoothstep(0.42,0.78,n2.r*0.7+n1.r*0.3);
alb=mix(to_linear(float3(0.22,0.50,0.72)),to_linear(float3(0.80,0.90,0.97)),frost*0.55+cr*0.78);
rgh=mix(0.09,0.62,frost*0.72+cr*0.85);met=0.05;cc=mix(0.90,0.18,frost);ao=1.0-cr*0.22;
N=dom_norm(dtex,wp,N,0.085,0.18+cr*0.26);
}else if(did==10){
float2 wpv=wp.xz*0.008;float2 warp=(ntex.sample(tsmp,wpv+float2(t*0.002,0)).rg-0.5)*0.30;
float2 lv1=wp.xz*0.011+warp+float2(t*0.005,-t*0.003),lv2=wp.xz*0.029-warp*0.8-float2(t*0.008,t*0.005);
float4 c1=ntex.sample(tsmp,lv1),c2=ntex.sample(tsmp,lv2);
float edge=min(c1.a,c2.a*1.18);float river=1.0-smoothstep(0.20,0.46,c1.r*0.66+c2.r*0.34);
float seam=max(1.0-smoothstep(0.03,0.22,edge),river*0.95);
float pulse=0.84+0.20*sin(t*1.8+c1.r*10.0);float heat=saturate(seam*pulse);
float3 mag=mix(float3(0.75,0.06,0.01),float3(3.2,0.72,0.04),smoothstep(0.18,0.62,heat));
mag=mix(mag,float3(5.0,2.8,0.80),smoothstep(0.72,1.0,heat));
float3 crust=to_linear(float3(0.042,0.034,0.036))*(0.62+0.64*c2.b);
float3 cn=dom_norm(dtex,wp,N,0.07,0.44);float csun=max(dot(cn,Ls),0.0)*0.45+0.08;
return float4(apply_aerial_fog(crust*sc*csun+mag*smoothstep(0.08,0.92,heat),wp,ce,ca,dist,Ls,sc,u),1.0);
}else if(did==11){
float3 bp=float3(lp.x*2.2,lp.y*0.30,lp.z*2.2);float gr=dtex.sample(tsmp,box_uv(bp,N)*0.55).a;
alb=saturate(alb*(0.62+0.68*gr));rgh=clamp(0.84+(0.5-gr)*0.22,0.68,0.98);ao=0.58+0.42*gr;
N=dom_norm(dtex,bp,N,0.75,0.42);
}else if(did==12){
float4 nv=tri_samp(ntex,wp,N,0.34);
alb=saturate(alb*(0.76+0.42*nv.b)*mix(float3(0.92,0.98,0.88),float3(1.12,1.04,0.84),nv.r));
rgh=clamp(0.64+(nv.b-0.5)*0.24,0.42,0.90);ao=0.62+0.38*nv.g;cc=0.14;
N=tri_norm(dtex,wp,N,0.46,0.36);
x_em+=alb*sc*(pow(saturate(dot(-V,Ls)),2.6)*0.42+0.12*saturate(dot(-N,Ls)));
}else if(did==13){
float4 n1=tri_samp(ntex,lp,N,0.32),n2=tri_samp(ntex,lp,N,0.95),dt=tri_samp(dtex,lp,N,0.52),tg=tri_samp(gtex,lp,N,0.42);
float frac=1.0-smoothstep(0.0,0.14,n1.a);
alb=saturate(alb*(0.70+0.46*tg.a)*(1.0-frac*0.42)*(0.86+0.24*dt.a));
float top=hblend(smoothstep(0.56,0.86,N.y),tg.b,0.62,0.18);
float bw=u.b_hor.w;
float3 cap=(bw>=0.04&&bw<0.115)?to_linear(float3(0.24,0.34,0.18)):((bw>=0.115&&bw<0.25)?to_linear(float3(0.86,0.92,0.98)):to_linear(u.b_pol.rgb)*0.82);
alb=mix(alb,cap*(0.78+0.38*tg.a),top*((bw>=0.115&&bw<0.25)?0.72:0.34));
x_em+=sc*(step(0.88,n2.b)*pow(max(dot(reflect(-V,N),Ls),0.0),40.0)*0.55);
rgh=clamp(rgh+(tg.a-0.5)*0.24-frac*0.1,0.34,0.96);ao=(0.64+0.36*dt.b)*(0.76+0.24*tg.b)*(1.0-frac*0.36);
N=tri_norm(gtex,lp,tri_norm(dtex,lp,N,0.52,0.32),0.46,0.48);
}else if(did==14){
if(N.y>0.5){
float2 cell=floor(wp.xz*0.5),fg=abs(fract(wp.xz*0.5)-0.5);float e=max(fg.x,fg.y);
float seam=smoothstep(0.455,0.492,e);float rib=step(0.28,e)*(1.0-seam);
float2 gr=abs(fract(wp.xz*4.0)-0.5);float slot=smoothstep(0.32,0.44,max(gr.x,gr.y))*(1.0-rib)*(1.0-seam);
float4 d1=dtex.sample(tsmp,wp.xz*0.42),n1=ntex.sample(tsmp,wp.xz*0.24),g1=gtex.sample(tsmp,wp.xz*0.85);
float pv=(hash21(cell)-0.5)*0.12;float wear=smoothstep(0.45,0.82,n1.r)*0.22;
alb=saturate(alb*(1.0+pv)*(0.90+0.16*d1.a+0.06*(g1.a-0.5))*(1.0-seam*0.46-slot*0.22)+wear*0.04);
rgh=clamp(0.22+seam*0.38+slot*0.26+(d1.a-0.5)*0.18-wear*0.12,0.12,0.86);
met=max(met,0.68);cc=0.44*(1.0-seam);ao=1.0-seam*0.38-slot*0.24;
float2 fn2=(d1.rg*2.0-1.0)*(0.06+slot*0.12)+(g1.rg*2.0-1.0)*0.04;N=normalize(N+float3(fn2.x,0.0,fn2.y));
}else if(N.y<-0.5){
float2 cg=abs(fract(wp.xz*0.25)-0.5);float rib=smoothstep(0.36,0.44,max(cg.x,cg.y));
alb=saturate(alb*mix(0.76,1.12,rib));rgh=mix(0.68,0.34,rib);met=mix(0.28,0.62,rib);ao=mix(0.78,1.0,rib);
}else{
float gr=dtex.sample(tsmp,box_uv(wp,N)*0.55).a;alb=saturate(alb*(0.90+0.16*gr));rgh=clamp(rgh+(gr-0.5)*0.14,0.20,0.85);
}
}else if(did==16){
float slod=in.local_pos.x;
if(slod<0.38){float ign=fract(52.9829189*fract(dot(in.position.xy,float2(0.06711056,0.00583715))));if(smoothstep(0.02,0.38,slod)<ign)discard_fragment();}
float mode=in.inst_color.a;float acc=smoothstep(0.55,0.85,in.uv.x);float hv=saturate(in.uv.y);
float mac=ntex.sample(tsmp,wp.xz*0.022).r;
float3 vc=in.vert_color.rgb,ic=in.inst_color.rgb;
if(mode<0.30){
alb=to_linear(vc*ic)*(0.86+0.26*mac);g_sss=hv;
}else if(mode<0.65){
alb=mix(to_linear(vc*float3(0.44,0.62,0.32)),to_linear(vc*ic),acc)*(0.90+0.18*mac);g_sss=hv*0.75;
}else if(mode<0.90){
float3 stc=(u.b_hor.w>0.65)?float3(0.14,0.13,0.13):float3(0.38,0.29,0.21);
alb=mix(to_linear(vc*stc),to_linear(vc*ic),acc)*(0.88+0.22*mac);g_sss=hv*0.35;
}else{
float3 bc=(u.b_hor.w>0.65)?to_linear(vc*float3(0.24,0.19,0.18)*(0.78+0.44*gtex.sample(tsmp,wp.xz*0.85).a)):to_linear(vc*ic*0.86);
float3 nc=to_linear(vc*ic);alb=mix(bc,nc,acc);
if(in.material.z>0.01){float pls=0.78+0.22*sin(t*2.4+wp.x*0.7+wp.z*0.5);x_em+=nc*(in.material.z*acc*acc*pls);}
}
em=0.0;met=0.0;rgh=clamp(0.74-hv*0.16,0.46,0.90);ao=mix(0.68,1.0,saturate(hv*1.25));
N=normalize(mix(N,float3(0.0,1.0,0.0),0.65));
}else if(did==17){
em=0.0;
if(N.y>0.5){
float2 rc=abs(fract(wp.xz*0.14)-0.5);float rseam=smoothstep(0.45,0.495,max(rc.x,rc.y));
float rd=dtex.sample(tsmp,wp.xz*0.18).a;
alb=saturate(alb*0.34*(0.86+0.24*rd)*(1.0-rseam*0.35));met=0.58;rgh=clamp(0.48+rseam*0.24+(rd-0.5)*0.14,0.28,0.88);ao=0.84-rseam*0.28;
}else{
float daa=1.0-smoothstep(450.0,1400.0,dist);
float2 hn=normalize(N.xz+float2(1e-5,0.0));float2 wt=float2(-hn.y,hn.x);
float hz=dot(wp.xz,wt);float fy=wp.y*(1.0/4.5),fx=hz*(1.0/3.2);
float vy=fract(fy),vx=fract(fx);
float wy=smoothstep(0.23,0.31,vy)*(1.0-smoothstep(0.75,0.83,vy));
float wx=smoothstep(0.11,0.17,vx)*(1.0-smoothstep(0.83,0.89,vx));
float mcol=smoothstep(0.43,0.47,abs(fract(fx*0.25)-0.5));
float win_a=wy*wx*(1.0-mcol);
float flr=floor(fy),bay=floor(fx),fid=floor(dot(wp.xz,hn)*0.05);
float wr=hash31(float3(bay,flr,fid)),fr=hash21(float2(flr,fid+13.7));
float sr=hash31(float3(floor(fx*0.5),flr,fid+7.1));
float lit=smoothstep(0.46,0.62,mix(wr,sr,0.42))*step(0.12,fr);
float br=0.58+0.68*hash21(float2(bay*1.7+flr*3.1,fid));
float3 wcol=mix(float3(1.0,0.74,0.34),float3(0.32,0.86,1.0),step(0.76,wr))*(0.85+0.30*saturate(1.0-abs(vy-0.53)*2.5));
float dt=dtex.sample(tsmp,float2(hz,wp.y)*0.12).a;
float3 a_st=saturate(alb*(0.86+0.18*dt)*(1.0-mcol*0.22));
float3 a_gl=alb*0.18+float3(0.015,0.028,0.048);
alb=mix(a_st,a_gl,win_a);met=mix(max(met,0.48),0.18,win_a);rgh=mix(clamp(rgh+(dt-0.5)*0.14,0.24,0.76),0.09,win_a);
cc=mix(0.18,0.85,win_a);ao=mix(0.88-mcol*0.18,0.62,win_a);
float wbst=max(in.material.z,0.85);
x_em+=wcol*(win_a*lit*br*wbst*(0.55+0.45*daa));
}
}
float sh=sample_shadow_pcf(shadow_tex,in.shadow_pos,in.position.xy,N,Ls,u.sun_dir.w);
int wk=int(round(u.w_params.x));float wi=u.w_params.y,wl=u.w_params.z,wet=u.w_params.w;
if(g_sss>0.01){x_em+=alb*sc*(pow(saturate(dot(-V,Ls)),3.0)*0.36+0.10*saturate(Ls.y))*g_sss*sh*(1.0-wi*0.5);}
if(wet>0.01&&did!=3){float uw=wet*saturate(N.y*1.4-0.15)*mix(0.22,1.0,sh);rgh=mix(rgh,0.12,uw*0.80);cc=max(cc,uw*0.82);alb*=1.0-uw*0.22;}
float3 Lo=eval_pbr_light(N,V,Ls,sc*(3.3*(1.0-wi*0.50)),alb,met,rgh,cc)*sh;
float st=smoothstep(900.0,2700.0,ca);
float3 wcol=weather_fog_col(wk,u.b_hor.rgb);
float3 samb=mix(mix(u.b_zen.rgb*0.64+u.b_hor.rgb*0.42,wcol*0.85,wi*0.62),float3(0.015,0.028,0.064),st)*mix(mix(0.42,1.0,sh),1.0,st);
float3 gamb=mix(to_linear(u.b_pol.rgb)*0.22,float3(0.038,0.11,0.26),st);
Lo+=mix(gamb,samb,N.y*0.5+0.5)*alb*(1.0-met*0.72)*ao;
float3 R=reflect(-V,N),F0=mix(float3(0.04),alb,met);
float3 Fibl=F0+(max(float3(1.0-rgh),F0)-F0)*pow(1.0-max(dot(N,V),0.0),5.0);
float3 sky_bounce=mix(gamb*0.85,samb*1.50+sc*pow(max(dot(R,Ls),0.0),4.0)*0.40*(1.0-wi*0.7),saturate(R.y*0.5+0.5));
Lo+=sky_bounce*(Fibl*(1.0-rgh*0.68)+cc*0.26)*ao*0.76;
if(wl>0.01){float3 lc=mix(float3(0.68,0.84,1.20),float3(1.20,0.52,0.22),step(3.5,u.w_params.x));Lo+=alb*lc*(wl*(0.24+0.44*saturate(N.y))*(1.0-met*0.6));}
int lc=min(int(u.fx_params.w),32);
for(int i=0;i<lc;++i){float3 to_l=lights[i].pos_radius.xyz-wp;float rad=max(lights[i].pos_radius.w,1.0);float d2=dot(to_l,to_l);if(d2>=rad*rad)continue;float d=sqrt(max(d2,1e-4));float fl=saturate(1.0-d/rad);float att=(fl*fl)/(1.0+0.028*d2);Lo+=eval_pbr_light(N,V,to_l/d,to_linear(lights[i].color_intensity.rgb)*(lights[i].color_intensity.w*att*2.6),alb,met,rgh,cc);}
Lo+=alb*em+x_em;
if(did!=3){Lo=apply_aerial_fog(Lo,wp,ce,ca,dist,Ls,sc,u);}
if(did==1&&ca>1500.0){float ov=smoothstep(1500.0,3000.0,ca);float nv=max(dot(pN,V),0.0);float rim=pow(1.0-nv,5.2)*(1.0-smoothstep(0.04,0.46,nv));Lo+=mix(float3(0.05,0.48,1.95),u.b_hor.rgb*2.6,0.30)*rim*ov*1.8;}
return float4(Lo,1.0);}
fragment float4 fs_transparent(SceneOut in [[stage_in]],bool ff [[front_facing]],constant FrameUniforms& u [[buffer(0)]],texture2d<float> ntex [[texture(0)]]){
if(!ff)discard_fragment();
int did=int(round(in.material.w));
float3 N=normalize(in.world_normal);float3 ce=u.camera_pos.xyz;float3 tc=ce-in.world_pos;float dist=length(tc);float3 V=tc/max(dist,1e-4);
float3 Ls=normalize(u.sun_dir.xyz),sc=to_linear(u.sun_color.rgb);float t=u.sun_color.w;float nv=max(dot(N,V),0.0);
if(did==7){float3 bc=to_linear(in.vert_color.rgb*in.inst_color.rgb);float em=max(in.material.z,0.0);float fade=smoothstep(3.5,7.8,dist)*(1.0-smoothstep(24.0,40.0,dist));float a=saturate(in.inst_color.a*fade);if(a<0.01)discard_fragment();return float4(bc*(0.85+em+u.w_params.z*0.95),a);}
if(did==5){
float3 wp=in.world_pos;float3 wind=float3(t*0.022,0.0,t*0.011);
float b1=tri_samp(ntex,wp*0.0022+wind*0.25,N,1.0).r,b2=tri_samp(ntex,wp*0.0065-wind*0.35,N,1.0).b;
float wisp=b1*0.64+b2*0.36;float fcore=pow(nv,1.75);
float eroded=smoothstep(0.10,0.86,fcore*1.12-(1.0-wisp)*0.78);
float nfade=smoothstep(24.0,175.0,dist),ffade=1.0-smoothstep(4600.0,10500.0,dist);
float hthin=mix(0.74,0.54,smoothstep(1550.0,3200.0,u.camera_pos.w));
float alpha=saturate(eroded*in.inst_color.a*hthin*nfade*ffade);if(alpha<0.01)discard_fragment();
float sw=saturate(dot(N,Ls)*0.48+0.62);float mie=pow(max(dot(-V,Ls),0.0),5.0);
float3 bt=to_linear(in.vert_color.rgb*in.inst_color.rgb);
float3 col=mix(float3(0.24,0.36,0.56)*bt,(sc*1.32+float3(0.14,0.16,0.20))*bt,smoothstep(0.18,0.88,sw*(0.72+0.44*wisp)));
return float4(col+sc*mie*(0.45+0.55*(1.0-nv)),alpha);}
float3 bc=to_linear(in.vert_color.rgb*in.inst_color.rgb);float fres=pow(1.0-nv,3.6);
float wave=0.5+0.5*sin(in.local_pos.y*0.18-t*4.5);
float grid=smoothstep(0.45,0.495,abs(fract(in.local_pos.x*0.06)-0.5))+smoothstep(0.45,0.495,abs(fract(in.local_pos.z*0.06)-0.5));
float alpha=saturate((0.015+0.52*fres+0.05*saturate(grid)*wave)*in.inst_color.a);float em=max(in.material.z,1.5);
return float4(bc*(em*(0.55+1.85*fres+0.25*wave)),alpha);}
fragment float4 fs_additive(SceneOut in [[stage_in]],bool ff [[front_facing]],constant FrameUniforms& u [[buffer(0)]]){
float3 N=normalize(in.world_normal);if(!ff)N=-N;
float3 V=normalize(u.camera_pos.xyz-in.world_pos);float nv=max(dot(N,V),0.0);
float3 bc=to_linear(in.vert_color.rgb*in.inst_color.rgb);
float ve=(in.vert_color.a<0.99)?(1.0-in.vert_color.a)*4.0:0.0;
float em=max(in.material.z+ve,1.9);float core=pow(nv,2.2);
float pulse=0.88+0.12*sin(in.world_pos.y*0.22-u.sun_color.w*8.0);
return float4(mix(bc,float3(1.0,0.97,0.92),core*0.24)*em*pulse,saturate((0.26+0.74*pow(nv,0.65))*in.inst_color.a));}
fragment float4 fs_bloom_extract(FullscreenOut in [[stage_in]],texture2d<float> st [[texture(0)]]){
constexpr sampler smp(coord::normalized,address::clamp_to_edge,filter::linear);
float2 inv=1.0/float2(st.get_width(),st.get_height());
float3 c0=st.sample(smp,in.uv+float2(-inv.x,-inv.y)).rgb,c1=st.sample(smp,in.uv+float2(inv.x,-inv.y)).rgb;
float3 c2=st.sample(smp,in.uv+float2(-inv.x,inv.y)).rgb,c3=st.sample(smp,in.uv+float2(inv.x,inv.y)).rgb;
float w0=1.0/(1.0+max(c0.r,max(c0.g,c0.b))),w1=1.0/(1.0+max(c1.r,max(c1.g,c1.b)));
float w2=1.0/(1.0+max(c2.r,max(c2.g,c2.b))),w3=1.0/(1.0+max(c3.r,max(c3.g,c3.b)));
float3 avg=(c0*w0+c1*w1+c2*w2+c3*w3)/max(w0+w1+w2+w3,1e-4);
float luma=dot(avg,float3(0.2126,0.7152,0.0722)),soft=clamp(luma-0.96,0.0,0.90);
soft=(soft*soft)/1.8001;
return float4(min(avg*(max(soft,luma-1.41)/max(luma,1e-4)),float3(10.0)),1.0);}
fragment float4 fs_bloom_down(FullscreenOut in [[stage_in]],texture2d<float> st [[texture(0)]]){
constexpr sampler smp(coord::normalized,address::clamp_to_edge,filter::linear);
float2 inv=1.0/float2(st.get_width(),st.get_height());
float3 c=st.sample(smp,in.uv).rgb*0.5;
c+=(st.sample(smp,in.uv+float2(-inv.x,-inv.y)).rgb+st.sample(smp,in.uv+float2(inv.x,-inv.y)).rgb+st.sample(smp,in.uv+float2(-inv.x,inv.y)).rgb+st.sample(smp,in.uv+float2(inv.x,inv.y)).rgb)*0.125;
return float4(c,1.0);}
fragment float4 fs_bloom_up(FullscreenOut in [[stage_in]],texture2d<float> st [[texture(0)]]){
constexpr sampler smp(coord::normalized,address::clamp_to_edge,filter::linear);
float2 inv=1.25/float2(st.get_width(),st.get_height());
float3 a=st.sample(smp,in.uv).rgb*4.0;
a+=(st.sample(smp,in.uv+float2(-inv.x,0)).rgb+st.sample(smp,in.uv+float2(inv.x,0)).rgb+st.sample(smp,in.uv+float2(0,-inv.y)).rgb+st.sample(smp,in.uv+float2(0,inv.y)).rgb)*2.0;
a+=st.sample(smp,in.uv+float2(-inv.x,-inv.y)).rgb+st.sample(smp,in.uv+float2(inv.x,-inv.y)).rgb+st.sample(smp,in.uv+float2(-inv.x,inv.y)).rgb+st.sample(smp,in.uv+float2(inv.x,inv.y)).rgb;
return float4(a*(1.0/16.0),1.0);}
static inline float3 aces_filmic(float3 x){return saturate((x*(2.51*x+0.03))/(x*(2.43*x+0.59)+0.14));}
fragment float4 fs_composite(FullscreenOut in [[stage_in]],constant FrameUniforms& u [[buffer(0)]],texture2d<float> htex [[texture(0)]],texture2d<float> btex [[texture(1)]]){
constexpr sampler smp(coord::normalized,address::clamp_to_edge,filter::linear);
float3 col=htex.sample(smp,in.uv).rgb+btex.sample(smp,in.uv).rgb*0.34;
float2 ctr=in.uv*2.0-1.0;float r=length(ctr);float2 dir=ctr/max(r,1e-4);float t=u.sun_color.w;
float re=saturate(u.fx_params.x);
if(re>0.005){float outer=smoothstep(0.84,1.42,r);float slo=noise3(float3(dir*5.2,r*2.0-t*5.2));float shi=pow(noise3(float3(dir*18.0,r*1.4-t*9.0)),2.4);float fil=outer*(0.24*slo+1.25*shi*(0.45+0.75*slo))*re;col+=mix(float3(1.85,0.26,0.02),float3(3.6,1.65,0.48),saturate(shi*1.4))*fil*0.95;}
float sf=saturate(u.fx_params.z);
if(sf>0.01){float ed=smoothstep(0.68,1.38,r);float rays=pow(noise3(float3(dir*15.0,t*7.5-r*2.4)),3.2);col+=float3(0.32,0.72,1.20)*ed*rays*sf*0.62;col*=1.0-ed*sf*0.10;}
float wi=u.w_params.y;
if(wi>0.05){float3 wc=weather_fog_col(int(round(u.w_params.x)),u.b_hor.rgb);col=mix(col,wc*0.82,smoothstep(0.76,1.48,r)*wi*0.22);}
if(u.w_params.z>0.01){col+=mix(float3(0.45,0.60,0.85),float3(0.80,0.35,0.14),step(3.5,u.w_params.x))*(u.w_params.z*0.10);}
col*=1.0-smoothstep(0.84,1.58,r)*0.18;
float lm=dot(col,float3(0.2126,0.7152,0.0722));
col*=mix(float3(0.95,0.98,1.05),float3(1.04,1.01,0.96),smoothstep(0.08,0.72,lm));
float3 mapped=aces_filmic(col*1.02);float ml=dot(mapped,float3(0.2126,0.7152,0.0722));
mapped=max(mix(float3(ml),mapped,1.07),float3(0.0));
float3 srgb=pow(mapped,float3(1.0/2.2));
float dmg=saturate(u.fx_params.y);
if(dmg>0.005){srgb=mix(srgb,float3(0.95,0.08,0.06),saturate(smoothstep(0.35,1.18,r)*dmg*0.75));}
return float4(saturate(srgb+(hash21(in.position.xy)-0.5)*(1.5/255.0)),1.0);}
struct HudOut{float4 position [[position]];float2 lu;float2 ps;float2 fu;float4 co;float4 pr;};
vertex HudOut vs_hud(const device HudQuad* qs [[buffer(0)]],constant FrameUniforms& u [[buffer(1)]],uint vid [[vertex_id]],uint iid [[instance_id]]){
HudQuad q=qs[iid];float4 r=q.rect,p=q.params;float2 c=float2(float((44u>>vid)&1u),float((50u>>vid)&1u)),px,ps,lu=c;
if(p.x>3.5){float2 d=r.zw-r.xy;float l=max(length(d),1e-3),hw=p.y+1.25,al=mix(-1.25,l+1.25,c.x),ac=mix(-hw,hw,c.y);float2 dr=d/l;px=r.xy+dr*al+float2(-dr.y,dr.x)*ac;ps=float2(l,p.y);lu=float2(al,ac);}else{px=r.xy+c*r.zw;ps=r.zw;}
return {float4(px.x*u.screen_params.z*2-1,1-px.y*u.screen_params.w*2,0,1),lu,ps,mix(q.uv_rect.xy,q.uv_rect.zw,c),q.color,p};}
fragment float4 fs_hud(HudOut in [[stage_in]],texture2d<float> ftex [[texture(0)]]){
float4 p=in.pr;float2 u=in.lu,s=in.ps;int m=int(round(p.x));float a=1,e=.75;
if(m==1){constexpr sampler fs(coord::normalized,address::clamp_to_edge,filter::nearest);if(ftex.sample(fs,in.fu).r>.5)return in.co;float sh=ftex.sample(fs,in.fu-float2(1./128,1./48)).r*step(1./7,u.y)*p.y*.68;if(sh>.1)return float4(.01,.02,.04,sh*in.co.a);discard_fragment();}
else if(m==0){float2 hs=s*.5;float r=min(p.y,min(hs.x,hs.y));float2 q=abs((u-.5)*s)-(hs-r);float d=length(max(q,0.f))+min(max(q.x,q.y),0.f)-r;a=1-smoothstep(-e,e,d);if(p.z>.5)a=saturate(a-(1-smoothstep(-e,e,d+p.z)));}
else if(m==2||m==3){float rad=min(s.x,s.y)*.5;float2 v=(u-.5)*2;float d=m==2?length(v):abs(v.x)+abs(v.y),aa=max((m==2?1.5:2.0)/max(rad,1.f),m==2?.02:.03);a=1-smoothstep(1-aa,1+aa,d);if(p.y>1e-3)a*=smoothstep(p.y-aa,p.y+aa,d);if(p.z>1e-3&&p.z<.999){float pi=3.1415927,hs=p.z*pi,df=atan2(v.x,-v.y)-(p.w+hs);df-=2*pi*floor((df+pi)/(2*pi));a*=1-smoothstep(-e,e,(abs(df)-hs)*max(d*rad,1.f));}}
else{a=1-smoothstep(s.y-e,s.y+e,length(float2(u.x-clamp(u.x,0.f,s.x),u.y)));}
in.co.a*=a;if(in.co.a<5e-3)discard_fragment();return in.co;}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metal_shader_has_world_space_skyscraper_did17_and_preserves_did4_and_did15() {
        assert!(SHADER_SOURCE.contains("else if(did==17)"));
        assert!(SHADER_SOURCE.contains("else if(did==4)"));
        assert!(SHADER_SOURCE.contains("else if(did==2||did==15)"));

        let d17_start = SHADER_SOURCE
            .find("else if(did==17)")
            .expect("did==17 present");
        let d17_slice =
            &SHADER_SOURCE[d17_start..d17_start + 1500.min(SHADER_SOURCE.len() - d17_start)];
        assert!(d17_slice.contains("wp.y*(1.0/4.5)"));
        assert!(d17_slice.contains("wp.xz"));
        assert!(!d17_slice.contains("discard_fragment"));
        assert!(d17_slice.contains("float3(1.0,0.74,0.34)"));
        assert!(d17_slice.contains("float3(0.32,0.86,1.0)"));
        assert!(d17_slice.contains("N.y>0.5"));

        // Verify Capital Cruiser did==4 remains untouched and local-space (`lp`)
        let d4_start = SHADER_SOURCE.find("else if(did==4)").expect("did==4");
        let d6_start = SHADER_SOURCE.find("else if(did==6)").expect("did==6");
        let d4_slice = &SHADER_SOURCE[d4_start..d6_start];
        assert!(d4_slice.contains("lp*0.036"));
        assert!(!d4_slice.contains("wp.y*(1.0/4.5)"));
    }
}
