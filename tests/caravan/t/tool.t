# caravan: `caravan tool install/list/upgrade/uninstall` put a distribution's commands on PATH,
# each tool in an environment of its own under $CARAVAN_HOME/tools, with launchers in
# $CARAVAN_HOME/bin (CARAVAN_HOME is set) or $CARAVAN_TOOL_BIN_DIR (PER-140).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use JSON::PP ();


my $app = cli(clean => 1);
my $dir = $app->dir;
my %env = $app->_env;
my $home = Path::Tiny::path($env{CARAVAN_HOME});
my $bin = $home->child('bin');
my $tools = $home->child('tools');
my $json = sub { JSON::PP::decode_json($tools->child(@_, 'tool.json')->slurp) };

$app->run("tool", "install", "App::FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Installed App-FatPacker [\d.]+: fatpack$/m, "installs the tool";
like $app->stderr, qr/^Installed \d+ dists? in .*\n \+ App-FatPacker [\d.]+\n(?s:.*)^Installed App-FatPacker /m, "... after the install's summary" or diag $app->stderr;
like $app->stderr, qr/^Installing App::FatPacker as a tool, for perl 5\.\d+\.\d+ \(\S+\)$/m, "... saying which perl";
like $app->stderr, qr/\Q$bin\E isn't on your PATH/, "... and that the bin directory isn't on PATH";
ok -x $bin->child('fatpack'), "a launcher in \$CARAVAN_HOME/bin";
my $launcher = $bin->child('fatpack')->slurp;
like $launcher, qr/\A#!\/bin\/sh\n# caravan-tool: App-FatPacker\n/, "... marked as the tool's";
like $launcher, qr/^unset PERL5LIB/m, "... without the shell's PERL5LIB";
like $launcher, qr/-I'\Q$tools\E\/App-FatPacker\/\.caravan' -MCaravan::Setup /, "... running with the tool's own modules";
for my $f (qw(cpanfile cpanfile.snapshot .caravan/env.json tool.json)) {
    ok $tools->child('App-FatPacker', $f)->exists, "the tool's $f";
}
my $tool = $json->('App-FatPacker');
is $tool->{module}, 'App::FatPacker';
is_deeply $tool->{executables}, ['fatpack'], "tool.json: the commands it owns";
ok -x $tool->{perl}{path}, "tool.json: the perl";
like $tool->{perl}{version}, qr/^5\.\d+\.\d+$/;
ok !glob("$tools/.new-*"), "no staging directory left";

$app->cmd("sh", "-c", "PERL5LIB=/nonexistent/lib exec $bin/fatpack help");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout . $app->stderr, qr/perldoc fatpack/, "the launcher runs the command";

$app->run_ok("tool", "list");
like $app->stdout, qr/^App-FatPacker [\d.]+ \(perl 5\.\d+\.\d+, \S+\)\n  - fatpack$/m, "tool list";

$app->run("tool", "install", "App::FatPacker");
is $app->exit_code, 0;
like $app->stderr, qr/^App-FatPacker [\d.]+ is already installed: fatpack$/m, "installing it again";
unlike $app->stderr, qr/Installing/, "... builds nothing";

for my $name (qw(fatpack App::FatPacker App-FatPacker)) {
    $app->run("tool", "upgrade", $name);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^App-FatPacker [\d.]+ is up to date: fatpack$/m, "tool upgrade $name";
}

# a library is refused, pointing to the ways to use one
$app->run("tool", "install", "Try::Tiny");
is $app->exit_code, 2, "a distribution without commands is refused";
like $app->stderr, qr/Try-Tiny has no commands/;
unlike $app->stderr, qr/^Installed \d+ dist|^ \+ /m, "... with no install summary before it" or diag $app->stderr;
like $app->stderr, qr/^  caravan add Try::Tiny /m;
like $app->stderr, qr/^  caravan run --with Try::Tiny /m;
like $app->stderr, qr/^  caravan lib install Try::Tiny /m;
ok !$tools->child('Try-Tiny')->exists && !glob("$tools/.new-*"), "... and leaves no tool behind";

$app->run("tool", "install", "ack");
isnt $app->exit_code, 0, "a bare command name isn't a module";
like $app->stderr, qr/caravan tool install App::Ack/, "... and the App:: module is suggested";

# inside caravan exec: the project's modules and Caravan::Isolate don't reach the tool
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run_ok("install");
$app->run("exec", "sh", "-c", "echo \"PERL5OPT=\$PERL5OPT\"; $bin/fatpack help");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^PERL5OPT=.*-MCaravan::Isolate/m, "in caravan exec";
like $app->stdout . $app->stderr, qr/perldoc fatpack/, "... the launcher works";
$dir->child('cpanfile')->remove;

# collisions: a file caravan didn't write is never replaced without --force
$app->run_ok("tool", "uninstall", "fatpack");
like $app->stderr, qr/^Removed App-FatPacker: fatpack$/m, "tool uninstall by command name";
ok !$bin->child('fatpack')->exists && !$tools->child('App-FatPacker')->exists, "... removes the launcher and the environment";
$bin->child('fatpack')->spew("#!/bin/sh\necho mine\n");
$app->run("tool", "install", "App::FatPacker");
is $app->exit_code, 2, "an existing command is refused";
like $app->stderr, qr/\Q$bin\E\/fatpack is already there, and caravan didn't write it/;
like $app->stderr, qr/--force/;
is $bin->child('fatpack')->slurp, "#!/bin/sh\necho mine\n", "... and left alone";
ok !$tools->child('App-FatPacker')->exists && !glob("$tools/.new-*"), "... with no tool installed";
$app->run("tool", "install", "--force", "App::FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
like $bin->child('fatpack')->slurp, qr/^# caravan-tool: App-FatPacker$/m, "--force replaces it";

# a second tool, with --with; upgrade --all
$app->run("tool", "install", "App::cpanminus", "--with", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Installed App-cpanminus [\d.]+: cpanm$/m;
$app->run_ok("tool", "list");
like $app->stdout, qr/^App-cpanminus [\d.]+ \(perl .*\)\n  with Try::Tiny\n  - cpanm$/m, "tool list shows --with";
ok $tools->child('App-cpanminus/cpanfile')->slurp =~ /requires 'Try::Tiny';/, "... in the tool's cpanfile";
$app->run("tool", "upgrade", "--all");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^App-FatPacker [\d.]+ is up to date/m, "upgrade --all";
like $app->stderr, qr/^App-cpanminus [\d.]+ is up to date/m;
unlike $app->stderr, qr/^ \+ |^Installed \d+ dist|^Installing App::FatPacker as a tool/m, "... and nothing else for an unchanged tool" or diag $app->stderr;

# a perl that's gone: flagged, and rebound with --perl
my $perl = $tool->{perl}{path};
my $rec = $json->('App-FatPacker');
$rec->{perl}{path} = "$dir/gone/bin/perl";
$tools->child('App-FatPacker/tool.json')->spew(JSON::PP::encode_json($rec));
$app->run_ok("tool", "list");
like $app->stdout, qr/^  ! its perl is gone: caravan tool upgrade --perl VERSION App-FatPacker$/m, "tool list flags a perl that's gone";
$app->run("tool", "upgrade", "App-FatPacker");
is $app->exit_code, 1, "upgrade without --perl fails";
like $app->stderr, qr/--perl VERSION App-FatPacker/;
$app->run("tool", "upgrade", "--perl", $perl, "App-FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Rebuilt App-FatPacker [\d.]+ for perl 5\.\d+\.\d+ \(\Q$perl\E\): fatpack$/m, "upgrade --perl rebinds it";
is $json->('App-FatPacker')->{perl}{path}, $perl;

# uninstall leaves a file it didn't write
$bin->child('cpanm')->spew("#!/bin/sh\necho mine\n");
$app->run_ok("tool", "uninstall", "App::cpanminus");
like $app->stderr, qr/left \Q$bin\E\/cpanm: caravan didn't write it/, "uninstall leaves another file alone";
is $bin->child('cpanm')->slurp, "#!/bin/sh\necho mine\n";
ok !$tools->child('App-cpanminus')->exists, "... and removes the tool";
$app->run("tool", "uninstall", "No::Such");
is $app->exit_code, 2, "uninstalling a tool that isn't there";

# CARAVAN_TOOL_BIN_DIR, recorded for uninstall
{
    local $ENV{CARAVAN_TOOL_BIN_DIR} = "$dir/mybin";
    $app->run("tool", "install", "--force", "App::cpanminus");
    is $app->exit_code, 0 or diag $app->stderr;
}
ok -x "$dir/mybin/cpanm", "CARAVAN_TOOL_BIN_DIR";
$app->run_ok("tool", "uninstall", "--all");
ok !-e "$dir/mybin/cpanm" && !$bin->child('fatpack')->exists, "uninstall --all, from where each was installed";
$app->run_ok("tool", "list");
like $app->stderr, qr/No tools installed/;

$app->run("install", "-g", "App::Ack");
like $app->stderr, qr/caravan tool install App::Ack/, "caravan install -g points to caravan tool install";
$app->run_ok("--help");
like $app->stdout, qr/^  tool\s+Install CPAN commands on your PATH/m, "caravan --help lists tool";
like $app->stdout, qr/^  caravan tool install Perl::Tidy /m, "... in the Perl::Tidy example";
for my $cmd (qw(install list upgrade uninstall)) {
    $app->run_ok("tool", $cmd, "--help");
    like $app->stdout, qr/^Usage: caravan tool \Q$cmd\E\b/m, "tool $cmd --help";
}

# a commit that fails (the bin directory can't be made): no install summary before the error
SKIP: {
    skip "root can write anywhere", 3 if $> == 0;
    my $ro = $dir->child("ro");
    $ro->mkpath;
    chmod 0555, "$ro";
    local $ENV{CARAVAN_TOOL_BIN_DIR} = "$ro/bin";
    $app->run("tool", "install", "App::FatPacker");
    chmod 0755, "$ro";
    isnt $app->exit_code, 0, "an unwritable bin directory fails the install" or diag $app->stderr;
    like $app->stderr, qr/^error: installing App-FatPacker into /m, "... saying why" or diag $app->stderr;
    unlike $app->stderr, qr/^Installed \d+ dist|^ \+ /m, "... with no install summary before it" or diag $app->stderr;
}

done_testing;
