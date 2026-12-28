# caravan: pure-Perl installs (PER-245). --pure-perl (caravan.toml's pure-perl, CARAVAN_PURE_PERL,
# or the shell's PUREPERL_ONLY=1 / --pureperl-only) builds with PUREPERL_ONLY=1 and
# --pureperl-only into an artifact repository of its own (<perl>-<arch>-pp), so compiled
# and pure-Perl builds never stand in for each other; a build that compiles XS anyway
# installs, named in a warning.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);
use JSON::PP ();

my $app = cli(clean => 1);
my $dir = $app->dir;
my %env = $app->_env;
my $home = Path::Tiny::path($env{CARAVAN_HOME});

# The test dists stand in for XS ones without a compiler: a "compiled" build is a file named
# like an extension in blib/arch (auto/Pkg/Pkg.$(DLEXT)), which make writes
#   Caravan-Test-PPFallback: XS with a pure-Perl fallback, which honours PUREPERL_ONLY=1
#   Caravan-Test-XSOnly: XS only, whatever it's asked
#   Caravan-Test-PPTool: a command (pptool) that needs Caravan::Test::PPFallback
#   Caravan-Test-MBFallback: Caravan-Test-PPFallback's Build.PL twin, which honours --pureperl-only
my @packages;
sub release {
    my ($name, %opt) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    (my $auto = "blib/arch/auto/$module") =~ s{::}{/}g;
    (my $base = $module) =~ s/.*:://;
    my $build = $dir->child("build/$name-1");
    $build->child($path)->parent->mkpath;
    my $xs = $opt{xs} eq 'always' ? '1' : $opt{xs} eq 'fallback' ? '!$pp' : '0';
    my $prereq = $opt{requires} ? "PREREQ_PM => { '$opt{requires}' => 0 }," : '';
    my $exe = $opt{script} ? "EXE_FILES => ['script/$opt{script}']," : '';
    if ($opt{mb}) {
        # Module::Build isn't in the test index: a Build.PL of its own, which writes a Build
        # that does what Module::Build's would here (build, and test doing nothing), and a
        # META that keeps Module::Build out of its configure requirements
        $build->child('META.json')->spew(qq({"name":"$name","version":"1","abstract":"x","author":["x"],"license":["perl_5"],"dynamic_config":1,"meta-spec":{"version":2},"release_status":"stable","prereqs":{"configure":{"requires":{"perl":"5.008"}}}}\n));
        $build->child('Build.PL')->spew(<<"PL");
my \$pp = grep { \$_ eq '--pureperl-only' } \@ARGV, split ' ', (\$ENV{PERL_MB_OPT} || '');
open my \$fh, '>', 'Build' or die \$!;
print \$fh <<"BUILD";
#!\$^X
use File::Path; use File::Copy;
my \\\$action = shift || 'build';
exit 0 if \\\$action ne 'build';
File::Path::make_path('blib/lib/@{[ $path =~ s{/[^/]+$}{}r =~ s{^lib/}{}r ]}', 'blib/arch', 'blib/script', 'blib/bin', 'blib/libdoc', 'blib/bindoc');
File::Copy::copy('$path', 'blib/$path') or die;
if (!\$pp) { require Config; File::Path::make_path('$auto'); open my \\\$x, '>', "$auto/$base.\\\$Config::Config{dlext}" or die }
BUILD
close \$fh; chmod 0755, 'Build';
require File::Copy; File::Copy::copy('META.json', 'MYMETA.json') or die;
PL
    } else {
    $build->child('Makefile.PL')->spew(<<"PL");
use ExtUtils::MakeMaker;
my \$pp = grep { \$_ eq 'PUREPERL_ONLY=1' } \@ARGV, split ' ', (\$ENV{PERL_MM_OPT} || '');
my \$xs = $xs;
WriteMakefile(NAME => "$module", VERSION_FROM => "$path", $prereq $exe);
sub MY::postamble { \$xs ? "pure_all :: fake_xs\\n\\nfake_xs :\\n\\t\\\$(NOECHO) \\\$(MKPATH) $auto\\n\\t\\\$(NOECHO) \\\$(TOUCH) $auto/$base.\\\$(DLEXT)\\n" : "" }
PL
    }
    $build->child($path)->spew(qq{package $module;\nour \$VERSION = "1";\n1;\n});
    if (my $s = $opt{script}) {
        $build->child("script/$s")->parent->mkpath;
        $build->child("script/$s")->spew("#!perl\nuse $opt{requires};\nprint qq{$s ok\\n};\n");
        chmod 0755, $build->child("script/$s");
    }
    my $authors = $dir->child('pan/authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name-1.tar.gz"), "$name-1") == 0 or die;
    push @packages, sprintf("%-40s %s  %s\n", $module, 1, "L/LO/LOCAL/$name-1.tar.gz");
}
release('Caravan-Test-PPFallback', xs => 'fallback');
release('Caravan-Test-XSOnly', xs => 'always');
release('Caravan-Test-MBFallback', xs => 'fallback', mb => 1);
release('Caravan-Test-PPTool', xs => 'none', requires => 'Caravan::Test::PPFallback', script => 'pptool');
$dir->child('pan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: " . @packages . "\n\n" . join "", sort @packages;
gzip \$text => $dir->child('pan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

delete local @ENV{qw(PERL_CPANM_OPT PERL_MM_OPT PERL_MB_OPT CARAVAN_PURE_PERL)};
local $ENV{CARAVAN_DEFAULT_INDEX} = $dir->child('pan')->stringify;

my $dlext = `$^X -MConfig -e 'print \$Config{dlext}'`;
my $env_json = sub { JSON::PP::decode_json($dir->child('.caravan/env.json')->slurp) };
# the build of $dist on @INC, as env.json has it
my $build_of = sub {
    my $dist = shift;
    my ($inc) = grep m{/\Q$dist\E-1/blib/}, @{ $env_json->()->{inc} };
    $inc && Path::Tiny::path($inc)->parent->parent;
};
my $so = sub { my ($b, $base, $module) = @_; $module =~ s{::}{/}g; $b->child("blib/arch/auto/$module/$base.$dlext") };
my $pp_repo = qr{/builds/[^/]+-pp/};

subtest 'an XS dist with a pure-Perl fallback' => sub {
    $app->write_cpanfile("requires 'Caravan::Test::PPFallback';\n");
    $app->run_ok("install");
    my $b = $build_of->('Caravan-Test-PPFallback');
    unlike $b, $pp_repo, "a plain install: the usual artifact repository";
    ok -e $so->($b, 'PPFallback', 'Caravan::Test::PPFallback'), "... and a compiled build";

    $app->run("install", "--pure-perl");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    my $pp = $build_of->('Caravan-Test-PPFallback');
    like $pp, $pp_repo, "... builds into the -pp artifact repository";
    ok !-e $so->($pp, 'PPFallback', 'Caravan::Test::PPFallback'), "... with no compiled extension";
    like $app->stderr, qr/built/i, "... a build of its own: the compiled one isn't reused";
    like $app->stderr, qr/^Installed 1 dist in \S+ \(built 1, pure-Perl\)$/m, "... and the summary says it's pure-Perl" or diag $app->stderr;
    is $env_json->()->{pure_perl}, JSON::PP::true, "env.json records it";
    is $env_json->()->{pure_perl_from}, 'explicit';

    $app->run_ok("run", "perl", "-MCaravan::Test::PPFallback", "-e", 'print $INC{"Caravan/Test/PPFallback.pm"}');
    unlike $app->stderr, qr/installing the project first/, "caravan run keeps the command line's choice";
    like $app->stdout, $pp_repo;

    $app->run_ok("run", "--with", "Caravan::Test::PPTool", "perl", "-MCaravan::Test::PPTool", "-e", 'print $INC{"Caravan/Test/PPTool.pm"}');
    like $app->stdout, $pp_repo, "caravan run --with: the extras are pure-Perl builds too";

    $app->run_ok("add", "Caravan::Test::PPTool");
    like $build_of->('Caravan-Test-PPFallback'), $pp_repo, "so does caravan add";
    like $build_of->('Caravan-Test-PPTool'), $pp_repo;
    $app->run_ok("remove", "Caravan::Test::PPTool");

    $app->run_ok("install");
    is $build_of->('Caravan-Test-PPFallback'), $b, "a plain caravan install goes back to the compiled build";
    unlike $app->stderr, qr/\bbuilt\b/i, "... reused, not built again" or diag $app->stderr;
    unlike $app->stderr, qr/pure-Perl/, "... a compiled install's summary doesn't say pure-Perl";
    is $env_json->()->{pure_perl}, JSON::PP::false;

    $app->run_ok("install", "--pure-perl");
    is $build_of->('Caravan-Test-PPFallback'), $pp, "and --pure-perl reuses the pure-Perl one";
    like $app->stderr, qr/^Up to date \(1 dist, pure-Perl\)$/m, "... up to date, pure-Perl" or diag $app->stderr;
};

subtest 'a Build.PL dist' => sub {
    $app->write_cpanfile("requires 'Caravan::Test::MBFallback';\n");
    $app->run_ok("install");
    my $b = $build_of->('Caravan-Test-MBFallback');
    unlike $b, $pp_repo;
    ok -e $so->($b, 'MBFallback', 'Caravan::Test::MBFallback'), "a plain install: compiled";
    $app->run("install", "--pure-perl");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    my $pp = $build_of->('Caravan-Test-MBFallback');
    like $pp, $pp_repo, "... into the -pp artifact repository";
    ok !-e $so->($pp, 'MBFallback', 'Caravan::Test::MBFallback'), "... built with --pureperl-only";
    unlike $app->stderr, qr/has no pure-Perl build/;
};

subtest 'CARAVAN_PURE_PERL=0 over the shell\'s, with nothing built yet' => sub {
    # nothing cached: what the build is configured with, not which repository is read
    for my $var (qw(PERL_MM_OPT PERL_MB_OPT)) {
        my $cold = cli(clean => 1);
        $cold->write_cpanfile("requires 'Caravan::Test::PPFallback';\nrequires 'Caravan::Test::MBFallback';\n");
        local $ENV{$var} = $var eq 'PERL_MM_OPT' ? "PUREPERL_ONLY=1" : "--pureperl-only";
        local $ENV{CARAVAN_PURE_PERL} = 0;
        $cold->run("install");
        is $cold->exit_code, 0, "$var's pure-Perl, CARAVAN_PURE_PERL=0" or diag $cold->stderr;
        my $env = JSON::PP::decode_json($cold->dir->child('.caravan/env.json')->slurp);
        for my $d (qw(PPFallback MBFallback)) {
            my ($inc) = grep m{/Caravan-Test-$d-1/blib/}, @{ $env->{inc} };
            my $b = Path::Tiny::path($inc)->parent->parent;
            unlike $b, $pp_repo, "... $d: the usual repository";
            ok -e $so->($b, $d, "Caravan::Test::$d"), "... and compiled: the shell's variable didn't reach its build";
        }
    }
    my $cold = cli(clean => 1);
    $cold->write_cpanfile("requires 'Caravan::Test::PPFallback';\nrequires 'Caravan::Test::MBFallback';\n");
    local $ENV{CARAVAN_PURE_PERL} = 1;
    $cold->run("install");
    is $cold->exit_code, 0, "CARAVAN_PURE_PERL=1, nothing built yet" or diag $cold->stderr;
    my $env = JSON::PP::decode_json($cold->dir->child('.caravan/env.json')->slurp);
    for my $d (qw(PPFallback MBFallback)) {
        my ($inc) = grep m{/Caravan-Test-$d-1/blib/}, @{ $env->{inc} };
        my $b = Path::Tiny::path($inc)->parent->parent;
        like $b, $pp_repo, "... $d: the -pp repository";
        ok !-e $so->($b, $d, "Caravan::Test::$d"), "... pure-Perl";
    }
};

subtest 'an XS-only dist' => sub {
    $app->write_cpanfile("requires 'Caravan::Test::PPFallback';\nrequires 'Caravan::Test::XSOnly';\n");
    my $warning = qr{^! Caravan-Test-XSOnly has no pure-Perl build: it compiled XS \(blib/arch/auto/Caravan/Test/XSOnly/XSOnly\.\Q$dlext\E\)$}m;
    $app->run("install", "--pure-perl");
    is $app->exit_code, 0, "installs in a pure-Perl install" or diag $app->stderr;
    like $app->stderr, $warning, "... with a warning naming the dist and its extension" or diag $app->stderr;
    unlike $app->stderr, qr/PPFallback has no/, "... only the one that compiled";
    like $build_of->('Caravan-Test-XSOnly'), $pp_repo, "... its build in the -pp artifact repository";
    ok -e $so->($build_of->('Caravan-Test-XSOnly'), 'XSOnly', 'Caravan::Test::XSOnly'), "... compiled";
    ok !-e $so->($build_of->('Caravan-Test-PPFallback'), 'PPFallback', 'Caravan::Test::PPFallback'), "... the others stay pure-Perl";
    like $dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-XSOnly-1$/m, "... and in the snapshot";

    $app->run_ok("install", "--pure-perl");
    like $app->stderr, $warning, "its cached pure-Perl build is checked too";

    $app->run("install", "-q", "--pure-perl");
    unlike $app->stderr, qr/has no pure-Perl build/, "-q: no warning";

    $app->run_ok("install");
    unlike $app->stderr, qr/has no pure-Perl build/, "a compiled install says nothing";

    $app->run("install", "--allow-xs");
    isnt $app->exit_code, 0, "--allow-xs is gone";
    like $app->stderr, qr/unexpected argument '--allow-xs'/, "... an unknown option" or diag $app->stderr;
};

subtest 'caravan.toml, and caravan run after it changes' => sub {
    $app->write_cpanfile("requires 'Caravan::Test::PPFallback';\nrequires 'Caravan::Test::XSOnly';\n");
    $app->run_ok("install");
    unlike $build_of->('Caravan-Test-PPFallback'), $pp_repo, "compiled";

    $dir->child('caravan.toml')->spew("[install]\npure-perl = true\n");
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/caravan\.toml's pure-perl asks for pure-Perl builds since the last `caravan install`/, "caravan exec says the install is out of date" or diag $app->stderr;
    $app->run_ok("run", "perl", "-e1");
    like $app->stderr, qr/^caravan run: caravan\.toml's pure-perl asks for pure-Perl builds, and the last install has compiled ones; installing the project first.*pure-Perl\)$/m, "caravan run installs again" or diag $app->stderr;
    like $build_of->('Caravan-Test-PPFallback'), $pp_repo, "... pure-Perl";
    is $env_json->()->{pure_perl_from}, 'caravan.toml';

    $app->run_ok("run", "perl", "-e1");
    unlike $app->stderr, qr/installing the project first/, "then it's up to date";

    $app->run("install", "--no-pure-perl");
    is $app->exit_code, 0, "--no-pure-perl overrides caravan.toml" or diag $app->stderr;
    unlike $build_of->('Caravan-Test-PPFallback'), $pp_repo;

    $dir->child('caravan.toml')->spew("[install]\npure-perl = true\n");
    $app->run_ok("install");
    like $app->stderr, qr/^! Caravan-Test-XSOnly has no pure-Perl build/m, "caravan.toml's pure-perl: the warning too";
    $dir->child('caravan.toml')->remove;
    $app->run_ok("run", "perl", "-e1");
    like $app->stderr, qr/^caravan run: the last install has pure-Perl builds, and nothing asks for them now; installing/m, "caravan.toml gone: compiled again" or diag $app->stderr;
    unlike $build_of->('Caravan-Test-PPFallback'), $pp_repo;
};

subtest "the shell's PUREPERL_ONLY, and CARAVAN_PURE_PERL" => sub {
    $app->write_cpanfile("requires 'Caravan::Test::PPFallback';\n");
    {
        local $ENV{PERL_MM_OPT} = "PUREPERL_ONLY=1";
        $app->run("install");
        is $app->exit_code, 0, "PERL_MM_OPT=PUREPERL_ONLY=1" or diag $app->stderr;
        like $build_of->('Caravan-Test-PPFallback'), $pp_repo, "... into the -pp artifact repository";
        ok !-e $so->($build_of->('Caravan-Test-PPFallback'), 'PPFallback', 'Caravan::Test::PPFallback'), "... pure-Perl";
        is $env_json->()->{pure_perl_from}, 'PERL_MM_OPT';

        local $ENV{CARAVAN_PURE_PERL} = 0;
        $app->run("install");
        is $app->exit_code, 0, "CARAVAN_PURE_PERL=0 wins over PERL_MM_OPT's PUREPERL_ONLY=1" or diag $app->stderr;
        unlike $build_of->('Caravan-Test-PPFallback'), $pp_repo, "... compiled";
        is $env_json->()->{pure_perl_from}, 'CARAVAN_PURE_PERL';
    }
    for my $b (glob "$home/builds/*/LOCAL/Caravan-Test-PPFallback-1") {
        my $compiled = -e $so->(Path::Tiny::path($b), 'PPFallback', 'Caravan::Test::PPFallback');
        is !!$compiled, $b !~ $pp_repo, "no mixing: $b " . ($compiled ? "is compiled" : "is pure-Perl");
    }
    $app->write_cpanfile("requires 'Caravan::Test::PPFallback';\nrequires 'Caravan::Test::XSOnly';\n");
    {
        local $ENV{PERL_MB_OPT} = "--pureperl-only";
        $app->run_ok("install");
        like $app->stderr, qr/^! Caravan-Test-XSOnly has no pure-Perl build/m, "PERL_MB_OPT=--pureperl-only: pure-Perl, with the warning";
        is $env_json->()->{pure_perl_from}, 'PERL_MB_OPT';
    }
    {
        local $ENV{CARAVAN_PURE_PERL} = 1;
        $app->run("install");
        is $app->exit_code, 0, "CARAVAN_PURE_PERL=1" or diag $app->stderr;
        like $build_of->('Caravan-Test-PPFallback'), $pp_repo;
        is $env_json->()->{pure_perl_from}, 'CARAVAN_PURE_PERL';
    }
    $app->run_ok("info", "--path", "Caravan::Test::PPFallback");
    like $app->stdout, $pp_repo, "CARAVAN_PURE_PERL unset: caravan info reads the build the install has";
    $app->run_ok("list");
    like $app->stdout, qr/Caravan-Test-PPFallback|Caravan::Test::PPFallback/, "... and so does caravan list" or diag $app->stderr;
    $app->run_ok("run", "perl", "-e1");
    like $app->stderr, qr/nothing asks for them now; installing/, "CARAVAN_PURE_PERL unset: caravan run installs again";
};

subtest 'caravan lib install' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run("lib", "install", "--pure-perl", "-L", $lib, "Caravan::Test::PPFallback");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Caravan/Test/PPFallback.pm", "... installs";
    ok !glob("$lib/lib/perl5/*/auto/Caravan/Test/PPFallback/*.$dlext"), "... with no compiled extension";

    $app->run("lib", "install", "--pure-perl", "-L", $lib, "Caravan::Test::XSOnly");
    is $app->exit_code, 0, "an XS-only dist installs" or diag $app->stderr;
    like $app->stderr, qr/^! Caravan-Test-XSOnly has no pure-Perl build: it compiled XS/m, "... with the warning";
    ok glob("$lib/lib/perl5/*/Caravan/Test/XSOnly.pm"), "... and is installed, compiled (in the arch directory)";

    my $lib2 = File::Temp::tempdir(CLEANUP => 1);
    {
        local $ENV{PERL_MM_OPT} = "PUREPERL_ONLY=1";
        $app->run("lib", "install", "-L", $lib2, "Caravan::Test::XSOnly");
        is $app->exit_code, 0, "the shell's PUREPERL_ONLY=1 counts as --pure-perl" or diag $app->stderr;
        like $app->stderr, qr/Caravan-Test-XSOnly has no pure-Perl build/;
    }

    # the shell's PERL_MM_OPT and PERL_MB_OPT together, for a dist with a fallback (from
    # cpm's 33_pureperl_only.t). A home with nothing built yet, so the build is this run's
    my $lib3 = File::Temp::tempdir(CLEANUP => 1);
    my $cold = cli(clean => 1);
    my $cold_home = Path::Tiny::path({ $cold->_env }->{CARAVAN_HOME});
    {
        local $ENV{PERL_MM_OPT} = "PUREPERL_ONLY=1";
        local $ENV{PERL_MB_OPT} = "--pureperl-only";
        $cold->run("lib", "install", "-L", $lib3, "Caravan::Test::PPFallback");
        is $cold->exit_code, 0, "PERL_MM_OPT and PERL_MB_OPT" or diag $cold->stderr;
    }
    my @builds = glob "$cold_home/builds/*/LOCAL/Caravan-Test-PPFallback-1";
    is scalar(@builds), 1, "... one build" or diag "@builds";
    like $builds[0], $pp_repo, "... in the -pp artifact repository";
    ok !-e $so->(Path::Tiny::path($builds[0]), 'PPFallback', 'Caravan::Test::PPFallback'), "... pure-Perl";
    ok -f "$lib3/lib/perl5/Caravan/Test/PPFallback.pm", "... installs";
    ok !glob("$lib3/lib/perl5/*/auto/Caravan/Test/PPFallback/*.$dlext"), "... with no compiled extension";
};

subtest 'caravan lib install over a compiled install' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    my $loads = sub { scalar `$^X -I$lib/lib/perl5 -MConfig -e 'use lib "$lib/lib/perl5/\$Config{archname}"; require Caravan::Test::PPFallback; print \$INC{"Caravan/Test/PPFallback.pm"}'` };
    $app->run_ok("lib", "install", "-L", $lib, "Caravan::Test::PPFallback");
    ok glob("$lib/lib/perl5/*/auto/Caravan/Test/PPFallback/*.$dlext"), "a compiled install";
    like $loads->(), qr{/lib/perl5/[^/]+/Caravan/Test/PPFallback\.pm$}, "... loads from the arch directory";

    $app->run("lib", "install", "--pure-perl", "-L", $lib, "Caravan::Test::PPFallback");
    is $app->exit_code, 0, "--pure-perl over it" or diag $app->stderr;
    unlike $app->stderr, qr/is up to date/, "... the compiled install doesn't count as installed" or diag $app->stderr;
    like $app->stderr, qr/^Installed 1 dist into .* \(perl [^,]+, pure-Perl\)$/m, "... the pure-Perl build replaces it, and the summary says so" or diag $app->stderr;
    ok !glob("$lib/lib/perl5/*/auto/Caravan/Test/PPFallback/*.$dlext"), "... the compiled extension is gone";
    ok !glob("$lib/lib/perl5/*/Caravan/Test/PPFallback.pm"), "... and so is the arch directory's copy of the module";
    is $loads->(), "$lib/lib/perl5/Caravan/Test/PPFallback.pm", "... so the pure-Perl one loads";
    ok glob("$lib/lib/perl5/*/auto/Caravan/Test/PPFallback/.packlist"), "... with its .packlist";

    $app->run_ok("lib", "install", "--pure-perl", "-L", $lib, "Caravan::Test::PPFallback");
    like $app->stderr, qr/is up to date/, "then it's up to date" or diag $app->stderr;
};

subtest 'a local directory built both ways' => sub {
    my $src = $dir->child('build/Caravan-Test-PPFallback-1');
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->run_ok("lib", "install", "-L", $lib, "$src");
    ok glob("$lib/lib/perl5/*/auto/Caravan/Test/PPFallback/*.$dlext"), "compiled";
    my $lib2 = File::Temp::tempdir(CLEANUP => 1);
    $app->run("lib", "install", "--pure-perl", "-L", $lib2, "$src");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    unlike $app->stderr, qr/has no pure-Perl build/, "... the first build's extension isn't in it" or diag $app->stderr;
    ok !glob("$lib2/lib/perl5/*/auto/Caravan/Test/PPFallback/*.$dlext"), "... nor installed";
    ok -e "$src/blib/arch/auto/Caravan/Test/PPFallback/PPFallback.$dlext", "... and the directory is left as it was";
};

subtest 'caravan tool install' => sub {
    my $tools = $home->child('tools');
    $app->run("tool", "install", "--pure-perl", "Caravan::Test::PPTool");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    my $tool = JSON::PP::decode_json($tools->child('Caravan-Test-PPTool/tool.json')->slurp);
    is $tool->{pure_perl}, JSON::PP::true, "tool.json records it";
    my $env = JSON::PP::decode_json($tools->child('Caravan-Test-PPTool/.caravan/env.json')->slurp);
    ok @{ $env->{inc} } && !grep(!/$pp_repo/, @{ $env->{inc} }), "the tool's builds are pure-Perl ones";
    $app->cmd($home->child('bin/pptool'));
    like $app->stdout, qr/pptool ok/, "the command runs";

    $app->run("tool", "install", "--pure-perl", "Caravan::Test::PPTool");
    like $app->stderr, qr/is already installed/, "installing it again the same way";
    $app->run("tool", "upgrade", "Caravan::Test::PPTool");
    is $app->exit_code, 0, "tool upgrade" or diag $app->stderr;
    $env = JSON::PP::decode_json($tools->child('Caravan-Test-PPTool/.caravan/env.json')->slurp);
    ok !grep(!/$pp_repo/, @{ $env->{inc} }), "... keeps it pure-Perl";

    $app->run("tool", "install", "Caravan::Test::PPTool");
    is $app->exit_code, 0, "without --pure-perl: installs it again" or diag $app->stderr;
    $env = JSON::PP::decode_json($tools->child('Caravan-Test-PPTool/.caravan/env.json')->slurp);
    ok !grep(/$pp_repo/, @{ $env->{inc} }), "... with compiled builds";
    ok !JSON::PP::decode_json($tools->child('Caravan-Test-PPTool/tool.json')->slurp)->{pure_perl};
};

done_testing;
