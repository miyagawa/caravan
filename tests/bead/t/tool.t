# bead: `bead tool install/list/upgrade/uninstall` put a distribution's commands on PATH,
# each tool in an environment of its own under $BEAD_HOME/tools, with launchers in
# $BEAD_HOME/bin (BEAD_HOME is set) or $BEAD_TOOL_BIN_DIR (PER-140).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use JSON::PP ();


my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
my %env = $app->_env;
my $home = Path::Tiny::path($env{BEAD_HOME});
my $bin = $home->child('bin');
my $tools = $home->child('tools');
my $json = sub { JSON::PP::decode_json($tools->child(@_, 'tool.json')->slurp) };

$app->cmd($bead, "tool", "install", "App::FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Installed App-FatPacker [\d.]+: fatpack$/m, "installs the tool";
like $app->stderr, qr/^Installed \d+ dists? in .*\n \+ App-FatPacker [\d.]+\n(?s:.*)^Installed App-FatPacker /m, "... after the install's summary" or diag $app->stderr;
like $app->stderr, qr/^Installing App::FatPacker as a tool, for perl 5\.\d+\.\d+ \(\S+\)$/m, "... saying which perl";
like $app->stderr, qr/\Q$bin\E isn't on your PATH/, "... and that the bin directory isn't on PATH";
ok -x $bin->child('fatpack'), "a launcher in \$BEAD_HOME/bin";
my $launcher = $bin->child('fatpack')->slurp;
like $launcher, qr/\A#!\/bin\/sh\n# bead-tool: App-FatPacker\n/, "... marked as the tool's";
like $launcher, qr/^unset PERL5LIB/m, "... without the shell's PERL5LIB";
like $launcher, qr/-I'\Q$tools\E\/App-FatPacker\/\.bead' -MBead::Setup /, "... running with the tool's own modules";
for my $f (qw(cpanfile cpanfile.snapshot .bead/env.json tool.json)) {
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

$app->cmd_ok($bead, "tool", "list");
like $app->stdout, qr/^App-FatPacker [\d.]+ \(perl 5\.\d+\.\d+, \S+\)\n  - fatpack$/m, "tool list";

$app->cmd($bead, "tool", "install", "App::FatPacker");
is $app->exit_code, 0;
like $app->stderr, qr/^App-FatPacker [\d.]+ is already installed: fatpack$/m, "installing it again";
unlike $app->stderr, qr/Installing/, "... builds nothing";

for my $name (qw(fatpack App::FatPacker App-FatPacker)) {
    $app->cmd($bead, "tool", "upgrade", $name);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^App-FatPacker [\d.]+ is up to date: fatpack$/m, "tool upgrade $name";
}

# a library is refused, pointing to the ways to use one
$app->cmd($bead, "tool", "install", "Try::Tiny");
is $app->exit_code, 2, "a distribution without commands is refused";
like $app->stderr, qr/Try-Tiny has no commands/;
unlike $app->stderr, qr/^Installed \d+ dist|^ \+ /m, "... with no install summary before it" or diag $app->stderr;
like $app->stderr, qr/^  bead add Try::Tiny /m;
like $app->stderr, qr/^  bead run --with Try::Tiny /m;
like $app->stderr, qr/^  bead lib install Try::Tiny /m;
ok !$tools->child('Try-Tiny')->exists && !glob("$tools/.new-*"), "... and leaves no tool behind";

$app->cmd($bead, "tool", "install", "ack");
is $app->exit_code, 2, "a bare command name isn't a module";
like $app->stderr, qr/bead tool install App::Ack/, "... and the App:: module is suggested";

# inside bead exec: the project's modules and Bead::Isolate don't reach the tool
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");
$app->cmd($bead, "exec", "sh", "-c", "echo \"PERL5OPT=\$PERL5OPT\"; $bin/fatpack help");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^PERL5OPT=.*-MBead::Isolate/m, "in bead exec";
like $app->stdout . $app->stderr, qr/perldoc fatpack/, "... the launcher works";
$dir->child('cpanfile')->remove;

# collisions: a file bead didn't write is never replaced without --force
$app->cmd_ok($bead, "tool", "uninstall", "fatpack");
like $app->stderr, qr/^Removed App-FatPacker: fatpack$/m, "tool uninstall by command name";
ok !$bin->child('fatpack')->exists && !$tools->child('App-FatPacker')->exists, "... removes the launcher and the environment";
$bin->child('fatpack')->spew("#!/bin/sh\necho mine\n");
$app->cmd($bead, "tool", "install", "App::FatPacker");
is $app->exit_code, 2, "an existing command is refused";
like $app->stderr, qr/\Q$bin\E\/fatpack is already there, and bead didn't write it/;
like $app->stderr, qr/--force/;
is $bin->child('fatpack')->slurp, "#!/bin/sh\necho mine\n", "... and left alone";
ok !$tools->child('App-FatPacker')->exists && !glob("$tools/.new-*"), "... with no tool installed";
$app->cmd($bead, "tool", "install", "--force", "App::FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
like $bin->child('fatpack')->slurp, qr/^# bead-tool: App-FatPacker$/m, "--force replaces it";

# a second tool, with --with; upgrade --all
$app->cmd($bead, "tool", "install", "App::cpanminus", "--with", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Installed App-cpanminus [\d.]+: cpanm$/m;
$app->cmd_ok($bead, "tool", "list");
like $app->stdout, qr/^App-cpanminus [\d.]+ \(perl .*\)\n  with Try::Tiny\n  - cpanm$/m, "tool list shows --with";
ok $tools->child('App-cpanminus/cpanfile')->slurp =~ /requires 'Try::Tiny';/, "... in the tool's cpanfile";
$app->cmd($bead, "tool", "upgrade", "--all");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^App-FatPacker [\d.]+ is up to date/m, "upgrade --all";
like $app->stderr, qr/^App-cpanminus [\d.]+ is up to date/m;
unlike $app->stderr, qr/^ \+ |^Installed \d+ dist|^Installing App::FatPacker as a tool/m, "... and nothing else for an unchanged tool" or diag $app->stderr;

# a perl that's gone: flagged, and rebound with --perl
my $perl = $tool->{perl}{path};
my $rec = $json->('App-FatPacker');
$rec->{perl}{path} = "$dir/gone/bin/perl";
$tools->child('App-FatPacker/tool.json')->spew(JSON::PP::encode_json($rec));
$app->cmd_ok($bead, "tool", "list");
like $app->stdout, qr/^  ! its perl is gone: bead tool upgrade --perl VERSION App-FatPacker$/m, "tool list flags a perl that's gone";
$app->cmd($bead, "tool", "upgrade", "App-FatPacker");
is $app->exit_code, 1, "upgrade without --perl fails";
like $app->stderr, qr/--perl VERSION App-FatPacker/;
$app->cmd($bead, "tool", "upgrade", "--perl", $perl, "App-FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Rebuilt App-FatPacker [\d.]+ for perl 5\.\d+\.\d+ \(\Q$perl\E\): fatpack$/m, "upgrade --perl rebinds it";
is $json->('App-FatPacker')->{perl}{path}, $perl;

# uninstall leaves a file it didn't write
$bin->child('cpanm')->spew("#!/bin/sh\necho mine\n");
$app->cmd_ok($bead, "tool", "uninstall", "App::cpanminus");
like $app->stderr, qr/left \Q$bin\E\/cpanm: bead didn't write it/, "uninstall leaves another file alone";
is $bin->child('cpanm')->slurp, "#!/bin/sh\necho mine\n";
ok !$tools->child('App-cpanminus')->exists, "... and removes the tool";
$app->cmd($bead, "tool", "uninstall", "No::Such");
is $app->exit_code, 2, "uninstalling a tool that isn't there";

# BEAD_TOOL_BIN_DIR, recorded for uninstall
{
    local $ENV{BEAD_TOOL_BIN_DIR} = "$dir/mybin";
    $app->cmd($bead, "tool", "install", "--force", "App::cpanminus");
    is $app->exit_code, 0 or diag $app->stderr;
}
ok -x "$dir/mybin/cpanm", "BEAD_TOOL_BIN_DIR";
$app->cmd_ok($bead, "tool", "uninstall", "--all");
ok !-e "$dir/mybin/cpanm" && !$bin->child('fatpack')->exists, "uninstall --all, from where each was installed";
$app->cmd_ok($bead, "tool", "list");
like $app->stderr, qr/No tools installed/;

$app->cmd($bead, "install", "-g", "App::Ack");
like $app->stderr, qr/bead tool install App::Ack/, "bead install -g points to bead tool install";
$app->cmd_ok($bead, "--help");
like $app->stdout, qr/^  tool\s+Install CPAN commands on your PATH/m, "bead --help lists tool";
like $app->stdout, qr/^  bead tool install Perl::Tidy /m, "... in the Perl::Tidy example";
for my $cmd (qw(install list upgrade uninstall)) {
    $app->cmd_ok($bead, "tool", $cmd, "--help");
    like $app->stdout, qr/^Usage: bead tool \Q$cmd\E\b/m, "tool $cmd --help";
}

# a commit that fails (the bin directory can't be made): no install summary before the error
SKIP: {
    skip "root can write anywhere", 3 if $> == 0;
    my $ro = $dir->child("ro");
    $ro->mkpath;
    chmod 0555, "$ro";
    local $ENV{BEAD_TOOL_BIN_DIR} = "$ro/bin";
    $app->cmd($bead, "tool", "install", "App::FatPacker");
    chmod 0755, "$ro";
    isnt $app->exit_code, 0, "an unwritable bin directory fails the install" or diag $app->stderr;
    like $app->stderr, qr/^error: installing App-FatPacker into /m, "... saying why" or diag $app->stderr;
    unlike $app->stderr, qr/^Installed \d+ dist|^ \+ /m, "... with no install summary before it" or diag $app->stderr;
}

done_testing;
