//! Embedded compact Metal Shading Language (MSL) library compiled at runtime.
//!
//! Compact formatting (stripped comments and indentation) minimizes `.const` binary
//! footprint while preserving readable line breaks for Metal shader diagnostics.

pub const SHADER_SOURCE: &str = r#"#include <metal_stdlib>
using namespace metal;
struct VertexIn{packed_float3 position;packed_float3 normal;packed_float2 uv;packed_float4 color;};
struct GpuInstance{float4x4 model;float4 color;float4 material;};
struct PointLight{float4 pos_radius;float4 color_intensity;};
struct FrameUniforms{float4x4 view_proj;float4x4 shadow_vp;float4 camera_pos;float4 camera_fwd;float4 camera_right;float4 camera_up;float4 sun_dir;float4 sun_color;float4 screen_params;float4 fx_params;};
struct HudQuad{float4 rect;float4 uv_rect;float4 color;float4 params;};
struct FullscreenOut{float4 position [[position]];float2 uv;};
struct SceneOut{float4 position [[position]];float3 world_pos;float3 local_pos;float3 world_normal;float2 uv;float4 vert_color;float4 inst_color;float4 material;float4 shadow_pos;};
static inline float hash21(float2 p){float3 p3=fract(float3(p.xyx)*0.1031);p3+=dot(p3,p3.yzx+33.33);return fract((p3.x+p3.y)*p3.z);}
static inline float hash31(float3 p){p=fract(p*0.1031);p+=dot(p,p.zyx+31.32);return fract((p.x+p.y)*p.z);}
static inline float3 hash33(float3 p){p=fract(p*float3(0.1031,0.1030,0.0973));p+=dot(p,p.yxz+33.33);return fract((p.xxy+p.yxx)*p.zyx);}
static inline float noise2(float2 p){float2 i=floor(p),f=fract(p),u=f*f*(3.0-2.0*f);return mix(mix(hash21(i),hash21(i+float2(1,0)),u.x),mix(hash21(i+float2(0,1)),hash21(i+float2(1,1)),u.x),u.y);}
static inline float fbm2(float2 p){float v=0.0,a=0.5;float2x2 rot=float2x2(0.8,-0.6,0.6,0.8);for(int i=0;i<4;++i){v+=a*noise2(p);p=rot*p*2.03+float2(17.1,31.7);a*=0.5;}return v;}
static inline float noise3(float3 p){float3 i=floor(p),f=fract(p),u=f*f*(3.0-2.0*f);float nx00=mix(hash31(i+float3(0,0,0)),hash31(i+float3(1,0,0)),u.x);float nx10=mix(hash31(i+float3(0,1,0)),hash31(i+float3(1,1,0)),u.x);float nx01=mix(hash31(i+float3(0,0,1)),hash31(i+float3(1,0,1)),u.x);float nx11=mix(hash31(i+float3(0,1,1)),hash31(i+float3(1,1,1)),u.x);return mix(mix(nx00,nx10,u.y),mix(nx01,nx11,u.y),u.z);}
static inline float fbm3(float3 p){float v=0.0,a=0.5;for(int i=0;i<4;++i){v+=a*noise3(p);p=p*2.05+float3(13.7,29.3,41.1);a*=0.5;}return v;}
static inline float3x3 cofactor3x3(float4x4 m){float3 c0=m[0].xyz,c1=m[1].xyz,c2=m[2].xyz;return float3x3(cross(c1,c2),cross(c2,c0),cross(c0,c1));}
static inline float3 to_linear(float3 c){return pow(max(c,float3(0.0)),float3(2.2));}
vertex float4 vs_shadow(const device VertexIn* verts [[buffer(0)]],const device GpuInstance* insts [[buffer(1)]],constant FrameUniforms& u [[buffer(2)]],uint vid [[vertex_id]],uint iid [[instance_id]]){return u.shadow_vp*(insts[iid].model*float4(float3(verts[vid].position),1.0));}
vertex FullscreenOut vs_fullscreen(uint vid [[vertex_id]]){FullscreenOut o;if(vid==0){o.position=float4(-1,1,0,1);o.uv=float2(0,0);}else if(vid==1){o.position=float4(-1,-3,0,1);o.uv=float2(0,2);}else{o.position=float4(3,1,0,1);o.uv=float2(2,0);}return o;}
static inline float3 eval_star_layer(float3 dir,float scale,float density,float time){float3 p=dir*scale,cell=floor(p),f=fract(p)-0.5,rnd=hash33(cell);float exist=step(density,rnd.z);float d=length(f-(rnd-0.5)*0.68);float core=exp(-d*d*85.0)*exist;float tw=0.82+0.18*sin(time*(2.5+rnd.x*5.0)+rnd.y*40.0);float lum=pow(rnd.x,2.0)*5.5+0.45;return mix(float3(0.45,0.72,1.0),float3(1.0,0.72,0.42),rnd.y)*(core*lum*tw);}
static inline float3 compute_atmo_sky(float3 rd,float3 sd,float3 sc,float alt){float st=smoothstep(900.0,2750.0,alt),ht=smoothstep(200.0,1600.0,alt);float hy=-0.02-0.14*smoothstep(250.0,3200.0,alt);float el=saturate((rd.y-hy)/max(1.0-hy,0.15));float sdot=max(dot(rd,sd),0.0),sh=pow(sdot,3.0);float3 zen=mix(float3(0.010,0.088,0.44),float3(0.002,0.012,0.080),ht);float3 hor=mix(float3(0.10,0.30,0.68),float3(0.76,0.40,0.14),0.20+0.68*sh);float3 sky=mix(hor,zen,pow(el,0.40));if(rd.y<hy){sky=mix(hor,mix(float3(0.18,0.11,0.07),float3(0.025,0.06,0.15),ht),saturate((hy-rd.y)*5.5));}sky+=sc*(pow(sdot,8.0)*0.35+pow(sdot,64.0)*1.10)*(1.0-0.65*st);float lb=exp(-pow((rd.y-hy)*14.0,2.0));float lv=smoothstep(600.0,1800.0,alt)*(1.0-smoothstep(2600.0,3900.0,alt));return sky*(1.0-st)+float3(0.08,0.52,1.35)*lb*lv*(0.45+0.55*sh);}
fragment float4 fs_sky(FullscreenOut in [[stage_in]],constant FrameUniforms& u [[buffer(0)]]){float2 ndc=float2(in.uv.x*2.0-1.0,1.0-in.uv.y*2.0);float3 rd=normalize(u.camera_fwd.xyz+ndc.x*u.camera_right.w*u.camera_right.xyz+ndc.y*u.camera_up.w*u.camera_up.xyz);float alt=u.camera_pos.w;float3 sd=normalize(u.sun_dir.xyz),sc=to_linear(u.sun_color.rgb);float t=u.sun_color.w;float st=smoothstep(900.0,2750.0,alt),sv=smoothstep(750.0,2400.0,alt);float3 col=compute_atmo_sky(rd,sd,sc,alt);float3 sbg=float3(0.0012,0.0020,0.0055);if(sv>0.005){float gd=dot(rd,normalize(float3(0.32,0.80,-0.50)));float band=exp(-gd*gd*10.0);float nn=fbm3(rd*3.8+float3(1.2,4.5,2.1)),nd=fbm3(rd*9.0-float3(2.0,1.0,3.0));float3 neb=mix(float3(0.008,0.022,0.068),float3(0.042,0.018,0.062),nd)*band*smoothstep(0.30,0.85,nn)*1.25;float3 stars=eval_star_layer(rd,125.0,0.945,t)+eval_star_layer(rd,235.0,0.958,t)*0.75+eval_star_layer(rd,380.0,0.968,t)*0.48;col+=(sbg+neb)*st+stars*(sv*mix(saturate(rd.y*2.5+0.15),1.0,st));}else{col+=sbg*st;}float sdot=max(dot(rd,sd),0.0);col+=sc*(smoothstep(0.9988,0.9996,sdot)*20.0+pow(sdot,280.0)*2.8+pow(sdot,24.0)*0.28*st);return float4(col,1.0);}
vertex SceneOut vs_scene(const device VertexIn* verts [[buffer(0)]],const device GpuInstance* insts [[buffer(1)]],constant FrameUniforms& u [[buffer(2)]],uint vid [[vertex_id]],uint iid [[instance_id]]){VertexIn v=verts[vid];GpuInstance inst=insts[iid];float3 lp=float3(v.position),ln=float3(v.normal);float4 wp=inst.model*float4(lp,1.0);float3 wn=cofactor3x3(inst.model)*ln;float wl=length(wn);wn=(wl>1e-5)?(wn/wl):float3(0,1,0);float3 os=float3(length(inst.model[0].xyz),length(inst.model[1].xyz),length(inst.model[2].xyz));SceneOut o;o.position=u.view_proj*wp;o.world_pos=wp.xyz;o.local_pos=lp*os;o.world_normal=wn;o.uv=float2(v.uv);o.vert_color=float4(v.color);o.inst_color=inst.color;o.material=inst.material;o.shadow_pos=u.shadow_vp*wp;return o;}
constant float2 POISSON_9[9]={float2(0.0,0.0),float2(0.52,0.24),float2(-0.56,0.34),float2(0.14,-0.62),float2(-0.38,-0.52),float2(0.84,-0.32),float2(-0.82,-0.18),float2(0.28,0.86),float2(-0.18,0.82)};
static inline float sample_shadow_pcf(depth2d<float> stex,float4 sp,float3 wp,float3 N,float3 L,float sf){if(sf<=0.01)return 1.0;float3 pr=sp.xyz/max(sp.w,1e-5);float2 uv=float2(pr.x*0.5+0.5,0.5-pr.y*0.5);if(uv.x<0.01||uv.x>0.99||uv.y<0.01||uv.y>0.99||pr.z<=0.0||pr.z>=1.0)return 1.0;float2 ed=min(uv,1.0-uv);float bf=smoothstep(0.01,0.08,min(ed.x,ed.y));float bias=0.0008+0.0022*(1.0-max(dot(N,L),0.0));float ref=saturate(pr.z-bias);float ang=hash21(floor(wp.xz*2.0))*6.2831853;float s=sin(ang),c=cos(ang);float2x2 rot=float2x2(c,-s,s,c);constexpr sampler ss(coord::normalized,address::clamp_to_edge,filter::linear,compare_func::less_equal);float acc=0.0;for(int i=0;i<9;++i){acc+=stex.sample_compare(ss,uv+(rot*POISSON_9[i])*(1.65/2048.0),ref);}return mix(1.0,acc*(1.0/9.0),sf*bf);}
static inline float3 eval_pbr_light(float3 N,float3 V,float3 L,float3 rad,float3 alb,float met,float rgh){float nl=max(dot(N,L),0.0);if(nl<=0.0001)return float3(0.0);float nv=max(dot(N,V),0.001);float3 H=normalize(V+L);float nh=max(dot(N,H),0.0),hv=max(dot(H,V),0.0);float a=max(rgh*rgh,0.045),a2=a*a;float dn=nh*nh*(a2-1.0)+1.0;float D=a2/(3.14159265*dn*dn+1e-5);float k=(rgh+1.0);k=(k*k)*0.125;float G=(nv/(nv*(1.0-k)+k))*(nl/(nl*(1.0-k)+k));float3 F0=mix(float3(0.04),alb,met);float3 F=F0+(1.0-F0)*pow(1.0-hv,5.0);return ((1.0-F)*(1.0-met)*alb*0.31830988+(D*G*F)/(4.0*nv*nl+0.001))*rad*nl;}
fragment float4 fs_opaque(SceneOut in [[stage_in]],bool ff [[front_facing]],constant FrameUniforms& u [[buffer(0)]],const device PointLight* lights [[buffer(1)]],depth2d<float> shadow_tex [[texture(0)]]){
float3 N=normalize(in.world_normal);if(!ff)N=-N;
float3 ce=u.camera_pos.xyz;float ca=u.camera_pos.w;float3 tc=ce-in.world_pos;float dist=length(tc);float3 V=tc/max(dist,1e-4);
float3 Ls=normalize(u.sun_dir.xyz),sc=to_linear(u.sun_color.rgb);float t=u.sun_color.w;
float3 alb=to_linear(in.vert_color.rgb*in.inst_color.rgb);float met=saturate(in.material.x),rgh=clamp(in.material.y,0.08,0.98);
float ve=(in.vert_color.a<0.99)?(1.0-in.vert_color.a)*4.0:0.0;float em=max(in.material.z,0.0)+ve;
int did=int(round(in.material.w));float3 x_em=float3(0.0);float ao=1.0;
float3 pN=normalize(in.world_pos-float3(0.0,-12060.0,0.0));
if(did==0){
float mc=(noise3(in.local_pos*18.0)-0.5)*0.05;alb=saturate(alb*(1.0+mc*1.5));rgh=clamp(rgh+mc*0.8,0.14,0.92);
x_em+=mix(float3(0.10,0.26,0.55),sc,0.4)*pow(1.0-max(dot(N,V),0.0),3.4)*0.14;
}else if(did==1){
float3 wp=in.world_pos;float rr=length(wp.xz);float apron=smoothstep(1250.0,2600.0,rr);
float is_conc=smoothstep(0.05,-0.02,in.vert_color.r-in.vert_color.b)*smoothstep(0.92,0.98,N.y)*(1.0-apron);
float warp=fbm2(wp.xz*0.018)*6.5;float strata=sin(wp.y*0.62+warp)*0.5+0.5;
float fine=fbm3(wp*0.42),macro=fbm2(wp.xz*0.011),slope=1.0-saturate(N.y);
float ripple=sin(wp.x*0.72+wp.z*0.35+fbm2(wp.xz*0.14)*4.5)*0.5+0.5;
float3 rband=mix(float3(0.13,0.055,0.025),float3(0.46,0.23,0.10),strata);
float3 sand=mix(alb*0.82,alb*1.18,macro)*(0.92+0.16*ripple);
float3 desert=mix(sand,alb*0.48+rband*0.62,smoothstep(0.14,0.52,slope));
desert*=0.80+0.40*fine;
float2 cg=abs(fract(wp.xz*0.25)-0.5);float cse=smoothstep(0.465,0.496,max(cg.x,cg.y));
float ctile=(hash21(floor(wp.xz*0.25))-0.5)*0.12;float cgrit=noise2(wp.xz*3.8)*0.10;
float3 conc=saturate(alb*(1.0+ctile-cse*0.32)+cgrit*0.04);
alb=mix(desert,conc,is_conc);
float halt=smoothstep(900.0,2200.0,ca);
float3 mesa_lift=to_linear(float3(0.56,0.39,0.26))*(0.84+0.32*macro);
alb=mix(alb,max(alb,mesa_lift),halt*smoothstep(650.0,1750.0,rr)*0.82);
float3 pole_match=to_linear(float3(0.68,0.48,0.33))*(0.86+0.28*macro);
alb=mix(alb,pole_match,smoothstep(1800.0,5200.0,rr)*0.78);
ao=mix(mix(1.0,0.68+0.32*strata,smoothstep(0.18,0.72,slope)),1.0-cse*0.28,is_conc);
ao=mix(ao,1.0,apron);
rgh=mix(clamp(mix(0.88,0.70,slope)+(fine-0.5)*0.16,0.45,0.96),clamp(0.76+cse*0.18-cgrit*0.5,0.52,0.94),is_conc);
float nx=noise3(wp*0.52+float3(0.2,0,0))-noise3(wp*0.52-float3(0.2,0,0));
float nz=noise3(wp*0.52+float3(0,0,0.2))-noise3(wp*0.52-float3(0,0,0.2));
float rip_d=cos(wp.x*0.72+wp.z*0.35+fbm2(wp.xz*0.14)*4.5)*(1.0-slope)*(1.0-is_conc)*(1.0-apron)*0.08;
N=normalize(N+float3(nx*(0.18+0.24*slope)+rip_d,0.0,nz*(0.18+0.24*slope)+rip_d*0.5)*(1.0-is_conc*0.7)*(1.0-apron));
N=normalize(mix(N,pN,apron));
}else if(did==2){
float3 p=in.local_pos*0.36,g=abs(fract(p)-0.5);
float seam=max(max(smoothstep(0.472,0.496,g.x)*(1.0-abs(N.x)),smoothstep(0.472,0.496,g.y)*(1.0-abs(N.y))),smoothstep(0.472,0.496,g.z)*(1.0-abs(N.z)));
float pt=(hash31(floor(p))-0.5)*0.12,wr=noise3(in.local_pos*1.4)*0.05;
alb=saturate(alb*(1.0+pt)*(1.0-seam*0.30)+wr*0.03);rgh=clamp(rgh+seam*0.20-wr*0.25,0.12,0.92);ao=1.0-seam*0.24;
}else if(did==3){
float scan=0.84+0.16*sin(in.world_pos.y*4.5-t*11.0);
em=max(em,2.2)*scan;x_em+=alb*(1.4+1.6*pow(1.0-max(dot(N,V),0.0),2.2));
}else if(did==4){
float3 lp=in.local_pos;float daa=1.0-smoothstep(900.0,2600.0,dist);
float3 mg=abs(fract(lp*0.042)-0.5);float ms=smoothstep(0.465,0.496,max(mg.x,mg.z))*(0.4+0.6*daa);
float pv=(hash31(floor(lp*0.042))-0.5)*0.14;float flk=smoothstep(0.55,0.85,1.0-abs(N.y));
float tr=smoothstep(10.0,3.0,abs(lp.y))*flk;
alb=saturate(alb*(1.0+pv)*(1.0-ms*0.34-tr*0.42));ao=1.0-ms*0.28-tr*0.32;rgh=clamp(rgh+ms*0.16,0.22,0.86);
float db=exp(-pow((abs(lp.y)-6.0)*0.28,2.0))+0.65*exp(-pow((lp.y-22.0)*0.32,2.0));
float ds=smoothstep(0.36,0.48,0.5-abs(fract(lp.y*0.22)-0.5));
float wid=hash31(floor(float3(lp.x*0.16,lp.y*0.22,lp.z*0.16)));
float dz=smoothstep(0.18,0.30,fract(lp.z*0.16))*smoothstep(0.86,0.74,fract(lp.z*0.16));
float dx=smoothstep(0.18,0.30,fract(lp.x*0.16))*smoothstep(0.86,0.74,fract(lp.x*0.16));
float wm=flk*saturate(db)*ds*step(0.72,wid)*max(dz,dx)*(0.35+0.65*daa);
x_em+=mix(float3(1.0,0.72,0.30),float3(0.28,0.82,1.0),step(0.88,wid))*wm*1.9;
}else if(did==6){
float3 dir=normalize(in.local_pos);
float cn=fbm3(dir*16.0+float3(2.3,0.7,1.9)),dn=fbm3(dir*42.0-float3(0.5,2.1,1.3));
float pole_des=smoothstep(0.74,0.92,dir.y);
float coast=cn+(dn-0.47)*0.24+pole_des*0.35;
float lm=smoothstep(0.41,0.47,coast),shw=smoothstep(0.37,0.42,coast)*(1.0-lm);
float3 oc=mix(float3(0.004,0.025,0.115),float3(0.014,0.11,0.24),shw*0.85+dn*0.25);
float3 can=mix(float3(0.26,0.11,0.04),float3(0.56,0.28,0.12),dn);
float3 hi=mix(can,float3(0.11,0.18,0.07),smoothstep(0.56,0.74,cn)*(1.0-pole_des));
float3 surf=mix(oc,hi,lm);
float3 pmatch=to_linear(float3(0.72,0.52,0.36))*(0.84+0.32*dn);
surf=mix(surf,pmatch,pole_des*0.86);
float3 cp=dir*24.0+float3(t*0.005,0,-t*0.003);
float sw=fbm3(cp+float3(fbm3(cp*1.6)*1.1));
float cld=smoothstep(0.51,0.70,sw)*(1.0-pole_des*0.65);
surf=mix(surf,float3(0.92,0.95,1.0),cld*0.78);
float nl=dot(N,Ls),day=smoothstep(-0.18,0.28,nl),sun_set=exp(-pow((nl-0.02)*7.5,2.0));
float ospec=pow(max(dot(N,normalize(V+Ls)),0.0),44.0)*(1.0-lm)*(1.0-cld)*day*0.85;
float nv=max(dot(N,V),0.0);
float rim=pow(1.0-nv,5.4)*smoothstep(0.48,0.04,nv);
float llit=smoothstep(-0.22,0.35,nl);
float3 rlimb=float3(0.05,0.50,2.05)*rim*(0.24+2.10*llit);
float3 slimb=float3(1.10,0.28,0.05)*sun_set*(0.10+0.50*rim);
return float4(surf*(sc*max(nl,0.0)*2.05+float3(0.012,0.024,0.055))+sc*ospec+rlimb+slimb,1.0);
}
float sh=sample_shadow_pcf(shadow_tex,in.shadow_pos,in.world_pos,N,Ls,u.sun_dir.w);
float3 Lo=eval_pbr_light(N,V,Ls,sc*3.4,alb,met,rgh)*sh;
float st=smoothstep(900.0,2700.0,ca);
float3 samb=mix(float3(0.09,0.20,0.46),float3(0.016,0.028,0.062),st);
float3 gamb=mix(float3(0.11,0.062,0.035),float3(0.04,0.12,0.28),st);
Lo+=mix(gamb,samb,N.y*0.5+0.5)*alb*(1.0-met*0.7)*ao;
float3 R=reflect(-V,N),F0=mix(float3(0.04),alb,met);
float3 Fibl=F0+(max(float3(1.0-rgh),F0)-F0)*pow(1.0-max(dot(N,V),0.0),5.0);
Lo+=mix(gamb*0.90,samb*1.45,saturate(R.y*0.5+0.5))*Fibl*(1.0-rgh*0.65)*ao*0.72;
int lc=min(int(u.fx_params.w),32);
for(int i=0;i<lc;++i){float3 to_l=lights[i].pos_radius.xyz-in.world_pos;float rad=max(lights[i].pos_radius.w,1.0);float d2=dot(to_l,to_l);if(d2>=rad*rad)continue;float d=sqrt(max(d2,1e-4));float fl=saturate(1.0-d/rad);float att=(fl*fl)/(1.0+0.030*d2);Lo+=eval_pbr_light(N,V,to_l/d,to_linear(lights[i].color_intensity.rgb)*(lights[i].color_intensity.w*att*2.6),alb,met,rgh);}
Lo+=alb*em+x_em;
if(did!=3){float af=1.0-smoothstep(650.0,1550.0,ca);if(af>0.005){float ft=(1.0-exp(-max(dist-160.0,0.0)*0.00030))*af*0.84;float sa=pow(max(dot(normalize(in.world_pos-ce),Ls),0.0),4.0);Lo=mix(Lo,mix(float3(0.16,0.34,0.62),float3(0.68,0.40,0.18),0.22+0.58*sa),ft);}}
if(did==1&&ca>1500.0){float ov=smoothstep(1500.0,3000.0,ca);float nv=max(dot(pN,V),0.0);float rim=pow(1.0-nv,5.2)*smoothstep(0.46,0.04,nv);Lo+=float3(0.05,0.48,1.95)*rim*ov*1.8;}
return float4(Lo,1.0);}
fragment float4 fs_transparent(SceneOut in [[stage_in]],bool ff [[front_facing]],constant FrameUniforms& u [[buffer(0)]]){
if(!ff)discard_fragment();
int did=int(round(in.material.w));
float3 N=normalize(in.world_normal);float3 ce=u.camera_pos.xyz;float3 tc=ce-in.world_pos;float dist=length(tc);float3 V=tc/max(dist,1e-4);
float3 Ls=normalize(u.sun_dir.xyz),sc=to_linear(u.sun_color.rgb);float t=u.sun_color.w;float nv=max(dot(N,V),0.0);
if(did==5){
float3 wp=in.world_pos;float3 wind=float3(t*0.022,0.0,t*0.011);
float3 p1=wp*0.0085+wind,p2=wp*0.023-wind*1.4;
float b1=fbm3(p1),b2=fbm3(p2),wisp=b1*0.64+b2*0.36;
float e=1.4;float gx=fbm3(p1+float3(0.14,0,0))-b1,gy=fbm3(p1+float3(0,0.14,0))-b1,gz=fbm3(p1+float3(0,0,0.14))-b1;
float3 Ns=normalize(N+float3(gx,gy,gz)*(e*2.4));
float fcore=pow(nv,1.85);
float eroded=smoothstep(0.16,0.78,fcore*1.38-(1.0-wisp)*0.56);
float nfade=smoothstep(24.0,175.0,dist),ffade=1.0-smoothstep(4600.0,10500.0,dist);
float hthin=mix(0.74,0.54,smoothstep(1550.0,3200.0,u.camera_pos.w));
float alpha=saturate(eroded*in.inst_color.a*hthin*nfade*ffade);
if(alpha<0.01)discard_fragment();
float sw=saturate(dot(Ns,Ls)*0.45+0.64);
float mie=pow(max(dot(-V,Ls),0.0),5.0);
float3 bt=to_linear(in.vert_color.rgb*in.inst_color.rgb);
float3 col=mix(float3(0.24,0.36,0.56)*bt,(sc*1.32+float3(0.14,0.16,0.20))*bt,smoothstep(0.18,0.90,sw*(0.74+0.42*wisp)));
col+=sc*mie*(0.45+0.60*(1.0-nv));
return float4(col,alpha);
}
float3 bc=to_linear(in.vert_color.rgb*in.inst_color.rgb);
float fres=pow(1.0-nv,3.6);
float wave=0.5+0.5*sin(in.local_pos.y*0.18-t*4.5);
float grid=smoothstep(0.45,0.495,abs(fract(in.local_pos.x*0.06)-0.5))+smoothstep(0.45,0.495,abs(fract(in.local_pos.z*0.06)-0.5));
float alpha=saturate((0.015+0.52*fres+0.05*saturate(grid)*wave)*in.inst_color.a);
float em=max(in.material.z,1.5);
return float4(bc*(em*(0.55+1.85*fres+0.25*wave)),alpha);}
fragment float4 fs_additive(SceneOut in [[stage_in]],bool ff [[front_facing]],constant FrameUniforms& u [[buffer(0)]]){
float3 N=normalize(in.world_normal);if(!ff)N=-N;
float3 V=normalize(u.camera_pos.xyz-in.world_pos);float nv=max(dot(N,V),0.0);
float3 bc=to_linear(in.vert_color.rgb*in.inst_color.rgb);
float ve=(in.vert_color.a<0.99)?(1.0-in.vert_color.a)*4.0:0.0;
float em=max(in.material.z+ve,1.9);
float core=pow(nv,2.2);float pulse=0.88+0.12*sin(in.world_pos.y*0.22-u.sun_color.w*8.0);
return float4(mix(bc,float3(1.0,0.97,0.92),core*0.24)*em*pulse,saturate((0.26+0.74*pow(nv,0.65))*in.inst_color.a));}
fragment float4 fs_bloom_extract(FullscreenOut in [[stage_in]],texture2d<float> st [[texture(0)]]){
constexpr sampler smp(coord::normalized,address::clamp_to_edge,filter::linear);
float2 inv=1.0/float2(st.get_width(),st.get_height());
float3 c0=st.sample(smp,in.uv+float2(-inv.x,-inv.y)).rgb,c1=st.sample(smp,in.uv+float2(inv.x,-inv.y)).rgb;
float3 c2=st.sample(smp,in.uv+float2(-inv.x,inv.y)).rgb,c3=st.sample(smp,in.uv+float2(inv.x,inv.y)).rgb;
float w0=1.0/(1.0+max(c0.r,max(c0.g,c0.b))),w1=1.0/(1.0+max(c1.r,max(c1.g,c1.b)));
float w2=1.0/(1.0+max(c2.r,max(c2.g,c2.b))),w3=1.0/(1.0+max(c3.r,max(c3.g,c3.b)));
float3 avg=(c0*w0+c1*w1+c2*w2+c3*w3)/max(w0+w1+w2+w3,1e-4);
float luma=dot(avg,float3(0.2126,0.7152,0.0722)),soft=clamp(luma-0.60,0.0,0.90);
soft=(soft*soft)/1.8001;
return float4(min(avg*(max(soft,luma-1.05)/max(luma,1e-4)),float3(12.0)),1.0);}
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
float3 col=htex.sample(smp,in.uv).rgb+btex.sample(smp,in.uv).rgb*0.40;
float2 ctr=in.uv*2.0-1.0;float r=length(ctr);float2 dir=ctr/max(r,1e-4);float t=u.sun_color.w;
float re=saturate(u.fx_params.x);
if(re>0.005){
float outer=smoothstep(0.84,1.42,r);
float slo=fbm3(float3(dir*6.5,r*2.2-t*5.2));
float shi=pow(noise3(float3(dir*18.0,r*1.4-t*9.0)),2.4);
float fil=outer*(0.24*slo+1.25*shi*(0.45+0.75*slo))*re;
float3 fire=mix(float3(1.85,0.26,0.02),float3(3.6,1.65,0.48),saturate(shi*1.4));
col+=fire*fil*0.95;
}
float sf=saturate(u.fx_params.z);
if(sf>0.01){float ed=smoothstep(0.68,1.38,r);float rays=pow(noise3(float3(dir*15.0,t*7.5-r*2.4)),3.2);col+=float3(0.32,0.72,1.20)*ed*rays*sf*0.62;col*=1.0-ed*sf*0.10;}
col*=1.0-smoothstep(0.88,1.62,r)*0.14;
float3 srgb=pow(max(aces_filmic(col*0.92),float3(0.0)),float3(1.0/2.2));
float dmg=saturate(u.fx_params.y);
if(dmg>0.005){srgb=mix(srgb,float3(0.95,0.08,0.06),saturate(smoothstep(0.35,1.18,r)*dmg*0.75));}
return float4(saturate(srgb+(hash21(in.position.xy)-0.5)*(1.0/255.0)),1.0);}
struct HudOut{float4 position [[position]];float2 local_uv;float2 px_size;float2 font_uv;float4 color;float4 params;};
constant float2 QUAD_CORNERS[6]={float2(0,0),float2(0,1),float2(1,0),float2(1,0),float2(0,1),float2(1,1)};
vertex HudOut vs_hud(const device HudQuad* quads [[buffer(0)]],constant FrameUniforms& u [[buffer(1)]],uint vid [[vertex_id]],uint iid [[instance_id]]){
HudQuad q=quads[iid];float2 c=QUAD_CORNERS[vid];float2 px,psz,luv=c;
if(q.params.x>3.5){float2 p0=q.rect.xy,d=q.rect.zw-p0;float len=max(length(d),0.001);float2 dr=d/len,nm=float2(-dr.y,dr.x);float hw=q.params.y+1.25;float al=mix(-1.25,len+1.25,c.x),ac=mix(-hw,hw,c.y);px=p0+dr*al+nm*ac;psz=float2(len,q.params.y);luv=float2(al,ac);}else{px=q.rect.xy+c*q.rect.zw;psz=q.rect.zw;}
HudOut o;o.position=float4((px.x*u.screen_params.z)*2.0-1.0,1.0-(px.y*u.screen_params.w)*2.0,0,1);o.local_uv=luv;o.px_size=psz;o.font_uv=mix(q.uv_rect.xy,q.uv_rect.zw,c);o.color=q.color;o.params=q.params;return o;}
fragment float4 fs_hud(HudOut in [[stage_in]],texture2d<float> ftex [[texture(0)]]){
int mode=int(round(in.params.x));float4 col=in.color;
if(mode==1){constexpr sampler fs(coord::normalized,address::clamp_to_edge,filter::nearest);float g=ftex.sample(fs,in.font_uv).r;float sh=ftex.sample(fs,in.font_uv-float2(1.0/128.0,1.0/48.0)).r*step(1.0/7.0,in.local_uv.y)*in.params.y*0.68;if(g>0.5)return col;if(sh>0.1)return float4(0.01,0.02,0.04,sh*col.a);discard_fragment();}
else if(mode==0){float2 hs=in.px_size*0.5,p=(in.local_uv-0.5)*in.px_size;float r=min(in.params.y,min(hs.x,hs.y));float2 q=abs(p)-(hs-float2(r));float d=length(max(q,0.0))+min(max(q.x,q.y),0.0)-r;float a=1.0-smoothstep(-0.75,0.75,d);if(in.params.z>0.5)a=saturate(a-(1.0-smoothstep(-0.75,0.75,d+in.params.z)));col.a*=a;if(col.a<0.005)discard_fragment();return col;}
else if(mode==2){float rad=min(in.px_size.x,in.px_size.y)*0.5;float2 p=(in.local_uv-0.5)*2.0;float d=length(p),aa=max(1.5/max(rad,1.0),0.02);float a=1.0-smoothstep(1.0-aa,1.0+aa,d);if(in.params.y>0.001)a*=smoothstep(in.params.y-aa,in.params.y+aa,d);if(in.params.z>0.001){a*=step(fract(atan2(p.x,-p.y)/6.2831853+1.0),in.params.z);}col.a*=a;if(col.a<0.005)discard_fragment();return col;}
else if(mode==3){float rad=min(in.px_size.x,in.px_size.y)*0.5;float2 p=abs((in.local_uv-0.5)*2.0);float d=p.x+p.y,aa=max(2.0/max(rad,1.0),0.03);float a=1.0-smoothstep(1.0-aa,1.0+aa,d);if(in.params.y>0.001)a*=smoothstep(in.params.y-aa,in.params.y+aa,d);col.a*=a;if(col.a<0.005)discard_fragment();return col;}
else{float cx=clamp(in.local_uv.x,0.0,in.px_size.x);float d=length(float2(in.local_uv.x-cx,in.local_uv.y));col.a*=1.0-smoothstep(in.px_size.y-0.75,in.px_size.y+0.75,d);if(col.a<0.005)discard_fragment();return col;}}
"#;
