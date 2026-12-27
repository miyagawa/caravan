# bead: pure-Perl installs (PER-245). --pure-perl (bead.toml's pure-perl, BEAD_PURE_PERL,
# or the shell's PUREPERL_ONLY=1 / --pureperl-only) builds with PUREPERL_ONLY=1 and
# --pureperl-only into an artifact repository of its own (<perl>-<arch>-pp), so compiled
# and pure-Perl builds never stand in for each other; a build that compiles XS anyway
# installs, named in a warning.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);
use JSON::PP ();

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
my %env = $app->_env;
my $home = Path::Tiny::path($env{BEAD_HOME});

# The test dists stand in for XS ones without a compiler: a "compiled" build is a file named
# like an extension in blib/arch (auto/Pkg/Pkg.$(DLEXT)), which make writes
#   Bead-Test-PPFallback: XS with a pure-Perl fallback, which honours PUREPERL_ONLY=1
#   Bead-Test-XSOnly: XS only, whatever it's asked
#   Bead-Test-PPTool: a command (pptool) that needs Bead::Test::PPFallback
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
    $build->child('Makefile.PL')->spew(<<"PL");
use ExtUtils::MakeMaker;
my \$pp = grep { \$_ eq 'PUREPERL_ONLY=1' } \@ARGV, split ' ', (\$ENV{PERL_MM_OPT} || '');
my \$xs = $xs;
WriteMakefile(NAME => "$module", VERSION_FROM => "$path", $prereq $exe);
sub MY::postamble { \$xs ? "pure_all :: fake_xs\\n\\nfake_xs :\\n\\t\\\$(NOECHO) \\\$(MKPATH) $auto\\n\\t\\\$(NOECHO) \\\$(TOUCH) $auto/$base.\\\$(DLEXT)\\n" : "" }
PL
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
release('Bead-Test-PPFallback', xs => 'fallback');
release('Bead-Test-XSOnly', xs => 'always');
release('Bead-Test-PPTool', xs => 'none', requires => 'Bead::Test::PPFallback', script => 'pptool');
$dir->child('pan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: " . @packages . "\n\n" . join "", sort @packages;
gzip \$text => $dir->child('pan/modules/02packages.details.txt.gz')->stringify or die $GzipError;

delete local @ENV{qw(PERL_CPANM_OPT PERL_MM_OPT PERL_MB_OPT BEAD_PURE_PERL)};
local $ENV{BEAD_DEFAULT_INDEX} = $dir->child('pan')->stringify;

my $dlext = `$^X -MConfig -e 'print \$Config{dlext}'`;
my $env_json = sub { JSON::PP::decode_json($dir->child('.bead/env.json')->slurp) };
# the build of $dist on @INC, as env.json has it
my $build_of = sub {
    my $dist = shift;
    my ($inc) = grep m{/\Q$dist\E-1/blib/}, @{ $env_json->()->{inc} };
    $inc && Path::Tiny::path($inc)->parent->parent;
};
my $so = sub { my ($b, $base, $module) = @_; $module =~ s{::}{/}g; $b->child("blib/arch/auto/$module/$base.$dlext") };
my $pp_repo = qr{/builds/[^/]+-pp/};

subtest 'an XS dist with a pure-Perl fallback' => sub {
    $app->write_cpanfile("requires 'Bead::Test::PPFallback';\n");
    $app->cmd_ok($bead, "install");
    my $b = $build_of->('Bead-Test-PPFallback');
    unlike $b, $pp_repo, "a plain install: the usual artifact repository";
    ok -e $so->($b, 'PPFallback', 'Bead::Test::PPFallback'), "... and a compiled build";

    $app->cmd($bead, "install", "--pure-perl");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    my $pp = $build_of->('Bead-Test-PPFallback');
    like $pp, $pp_repo, "... builds into the -pp artifact repository";
    ok !-e $so->($pp, 'PPFallback', 'Bead::Test::PPFallback'), "... with no compiled extension";
    like $app->stderr, qr/built/i, "... a build of its own: the compiled one isn't reused";
    like $app->stderr, qr/^Installed 1 dist in \S+ \(built 1, pure-Perl\)$/m, "... and the summary says it's pure-Perl" or diag $app->stderr;
    is $env_json->()->{pure_perl}, JSON::PP::true, "env.json records it";
    is $env_json->()->{pure_perl_from}, 'explicit';

    $app->cmd_ok($bead, "run", "perl", "-MBead::Test::PPFallback", "-e", 'print $INC{"Bead/Test/PPFallback.pm"}');
    unlike $app->stderr, qr/installing the project first/, "bead run keeps the command line's choice";
    like $app->stdout, $pp_repo;

    $app->cmd_ok($bead, "run", "--with", "Bead::Test::PPTool", "perl", "-MBead::Test::PPTool", "-e", 'print $INC{"Bead/Test/PPTool.pm"}');
    like $app->stdout, $pp_repo, "bead run --with: the extras are pure-Perl builds too";

    $app->cmd_ok($bead, "add", "Bead::Test::PPTool");
    like $build_of->('Bead-Test-PPFallback'), $pp_repo, "so does bead add";
    like $build_of->('Bead-Test-PPTool'), $pp_repo;
    $app->cmd_ok($bead, "remove", "Bead::Test::PPTool");

    $app->cmd_ok($bead, "install");
    is $build_of->('Bead-Test-PPFallback'), $b, "a plain bead install goes back to the compiled build";
    unlike $app->stderr, qr/\bbuilt\b/i, "... reused, not built again" or diag $app->stderr;
    unlike $app->stderr, qr/pure-Perl/, "... a compiled install's summary doesn't say pure-Perl";
    is $env_json->()->{pure_perl}, JSON::PP::false;

    $app->cmd_ok($bead, "install", "--pure-perl");
    is $build_of->('Bead-Test-PPFallback'), $pp, "and --pure-perl reuses the pure-Perl one";
    like $app->stderr, qr/^Up to date \(1 dist, pure-Perl\)$/m, "... up to date, pure-Perl" or diag $app->stderr;
};

subtest 'an XS-only dist' => sub {
    $app->write_cpanfile("requires 'Bead::Test::PPFallback';\nrequires 'Bead::Test::XSOnly';\n");
    my $warning = qr{^! Bead-Test-XSOnly has no pure-Perl build: it compiled XS \(blib/arch/auto/Bead/Test/XSOnly/XSOnly\.\Q$dlext\E\)$}m;
    $app->cmd($bead, "install", "--pure-perl");
    is $app->exit_code, 0, "installs in a pure-Perl install" or diag $app->stderr;
    like $app->stderr, $warning, "... with a warning naming the dist and its extension" or diag $app->stderr;
    unlike $app->stderr, qr/PPFallback has no/, "... only the one that compiled";
    like $build_of->('Bead-Test-XSOnly'), $pp_repo, "... its build in the -pp artifact repository";
    ok -e $so->($build_of->('Bead-Test-XSOnly'), 'XSOnly', 'Bead::Test::XSOnly'), "... compiled";
    ok !-e $so->($build_of->('Bead-Test-PPFallback'), 'PPFallback', 'Bead::Test::PPFallback'), "... the others stay pure-Perl";
    like $dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-XSOnly-1$/m, "... and in the snapshot";

    $app->cmd_ok($bead, "install", "--pure-perl");
    like $app->stderr, $warning, "its cached pure-Perl build is checked too";

    $app->cmd($bead, "install", "-q", "--pure-perl");
    unlike $app->stderr, qr/has no pure-Perl build/, "-q: no warning";

    $app->cmd_ok($bead, "install");
    unlike $app->stderr, qr/has no pure-Perl build/, "a compiled install says nothing";

    $app->cmd($bead, "install", "--allow-xs", "Bead::Test::XSOnly");
    isnt $app->exit_code, 0, "--allow-xs is gone";
};

subtest 'bead.toml, and bead run after it changes' => sub {
    $app->write_cpanfile("requires 'Bead::Test::PPFallback';\nrequires 'Bead::Test::XSOnly';\n");
    $app->cmd_ok($bead, "install");
    unlike $build_of->('Bead-Test-PPFallback'), $pp_repo, "compiled";

    $dir->child('bead.toml')->spew("[install]\npure-perl = true\n");
    $app->cmd($bead, "exec", "perl", "-e1");
    like $app->stderr, qr/bead\.toml's pure-perl asks for pure-Perl builds since the last `bead install`/, "bead exec says the install is out of date" or diag $app->stderr;
    $app->cmd_ok($bead, "run", "perl", "-e1");
    like $app->stderr, qr/^bead run: bead\.toml's pure-perl asks for pure-Perl builds, and the last install has compiled ones; installing the project first.*pure-Perl\)$/m, "bead run installs again" or diag $app->stderr;
    like $build_of->('Bead-Test-PPFallback'), $pp_repo, "... pure-Perl";
    is $env_json->()->{pure_perl_from}, 'bead.toml';

    $app->cmd_ok($bead, "run", "perl", "-e1");
    unlike $app->stderr, qr/installing the project first/, "then it's up to date";

    $app->cmd($bead, "install", "--no-pure-perl");
    is $app->exit_code, 0, "--no-pure-perl overrides bead.toml" or diag $app->stderr;
    unlike $build_of->('Bead-Test-PPFallback'), $pp_repo;

    $dir->child('bead.toml')->spew("[install]\npure-perl = true\n");
    $app->cmd_ok($bead, "install");
    like $app->stderr, qr/^! Bead-Test-XSOnly has no pure-Perl build/m, "bead.toml's pure-perl: the warning too";
    $dir->child('bead.toml')->remove;
    $app->cmd_ok($bead, "run", "perl", "-e1");
    like $app->stderr, qr/^bead run: the last install has pure-Perl builds, and nothing asks for them now; installing/m, "bead.toml gone: compiled again" or diag $app->stderr;
    unlike $build_of->('Bead-Test-PPFallback'), $pp_repo;
};

subtest "the shell's PUREPERL_ONLY, and BEAD_PURE_PERL" => sub {
    $app->write_cpanfile("requires 'Bead::Test::PPFallback';\n");
    {
        local $ENV{PERL_MM_OPT} = "PUREPERL_ONLY=1";
        $app->cmd($bead, "install");
        is $app->exit_code, 0, "PERL_MM_OPT=PUREPERL_ONLY=1" or diag $app->stderr;
        like $build_of->('Bead-Test-PPFallback'), $pp_repo, "... into the -pp artifact repository";
        ok !-e $so->($build_of->('Bead-Test-PPFallback'), 'PPFallback', 'Bead::Test::PPFallback'), "... pure-Perl";
        is $env_json->()->{pure_perl_from}, 'PERL_MM_OPT';

        local $ENV{BEAD_PURE_PERL} = 0;
        $app->cmd($bead, "install");
        is $app->exit_code, 0, "BEAD_PURE_PERL=0 wins over PERL_MM_OPT's PUREPERL_ONLY=1" or diag $app->stderr;
        unlike $build_of->('Bead-Test-PPFallback'), $pp_repo, "... compiled";
        is $env_json->()->{pure_perl_from}, 'BEAD_PURE_PERL';
    }
    for my $b (glob "$home/builds/*/LOCAL/Bead-Test-PPFallback-1") {
        my $compiled = -e $so->(Path::Tiny::path($b), 'PPFallback', 'Bead::Test::PPFallback');
        is !!$compiled, $b !~ $pp_repo, "no mixing: $b " . ($compiled ? "is compiled" : "is pure-Perl");
    }
    $app->write_cpanfile("requires 'Bead::Test::PPFallback';\nrequires 'Bead::Test::XSOnly';\n");
    {
        local $ENV{PERL_MB_OPT} = "--pureperl-only";
        $app->cmd_ok($bead, "install");
        like $app->stderr, qr/^! Bead-Test-XSOnly has no pure-Perl build/m, "PERL_MB_OPT=--pureperl-only: pure-Perl, with the warning";
        is $env_json->()->{pure_perl_from}, 'PERL_MB_OPT';
    }
    {
        local $ENV{BEAD_PURE_PERL} = 1;
        $app->cmd($bead, "install");
        is $app->exit_code, 0, "BEAD_PURE_PERL=1" or diag $app->stderr;
        like $build_of->('Bead-Test-PPFallback'), $pp_repo;
        is $env_json->()->{pure_perl_from}, 'BEAD_PURE_PERL';
    }
    $app->cmd_ok($bead, "run", "perl", "-e1");
    like $app->stderr, qr/nothing asks for them now; installing/, "BEAD_PURE_PERL unset: bead run installs again";
};

subtest 'bead lib install' => sub {
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd($bead, "lib", "install", "--pure-perl", "-L", $lib, "Bead::Test::PPFallback");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/Test/PPFallback.pm", "... installs";
    ok !glob("$lib/lib/perl5/*/auto/Bead/Test/PPFallback/*.$dlext"), "... with no compiled extension";

    $app->cmd($bead, "lib", "install", "--pure-perl", "-L", $lib, "Bead::Test::XSOnly");
    is $app->exit_code, 0, "an XS-only dist installs" or diag $app->stderr;
    like $app->stderr, qr/^! Bead-Test-XSOnly has no pure-Perl build: it compiled XS/m, "... with the warning";
    ok glob("$lib/lib/perl5/*/Bead/Test/XSOnly.pm"), "... and is installed, compiled (in the arch directory)";

    my $lib2 = File::Temp::tempdir(CLEANUP => 1);
    {
        local $ENV{PERL_MM_OPT} = "PUREPERL_ONLY=1";
        $app->cmd($bead, "lib", "install", "-L", $lib2, "Bead::Test::XSOnly");
        is $app->exit_code, 0, "the shell's PUREPERL_ONLY=1 counts as --pure-perl" or diag $app->stderr;
        like $app->stderr, qr/Bead-Test-XSOnly has no pure-Perl build/;
    }
};

subtest 'bead tool install' => sub {
    my $tools = $home->child('tools');
    $app->cmd($bead, "tool", "install", "--pure-perl", "Bead::Test::PPTool");
    is $app->exit_code, 0, "--pure-perl" or diag $app->stderr;
    my $tool = JSON::PP::decode_json($tools->child('Bead-Test-PPTool/tool.json')->slurp);
    is $tool->{pure_perl}, JSON::PP::true, "tool.json records it";
    my $env = JSON::PP::decode_json($tools->child('Bead-Test-PPTool/.bead/env.json')->slurp);
    ok @{ $env->{inc} } && !grep(!/$pp_repo/, @{ $env->{inc} }), "the tool's builds are pure-Perl ones";
    $app->cmd($home->child('bin/pptool'));
    like $app->stdout, qr/pptool ok/, "the command runs";

    $app->cmd($bead, "tool", "install", "--pure-perl", "Bead::Test::PPTool");
    like $app->stderr, qr/is already installed/, "installing it again the same way";
    $app->cmd($bead, "tool", "upgrade", "Bead::Test::PPTool");
    is $app->exit_code, 0, "tool upgrade" or diag $app->stderr;
    $env = JSON::PP::decode_json($tools->child('Bead-Test-PPTool/.bead/env.json')->slurp);
    ok !grep(!/$pp_repo/, @{ $env->{inc} }), "... keeps it pure-Perl";

    $app->cmd($bead, "tool", "install", "Bead::Test::PPTool");
    is $app->exit_code, 0, "without --pure-perl: installs it again" or diag $app->stderr;
    $env = JSON::PP::decode_json($tools->child('Bead-Test-PPTool/.bead/env.json')->slurp);
    ok !grep(/$pp_repo/, @{ $env->{inc} }), "... with compiled builds";
    ok !JSON::PP::decode_json($tools->child('Bead-Test-PPTool/tool.json')->slurp)->{pure_perl};
};

done_testing;
