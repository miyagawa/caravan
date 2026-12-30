# caravan: `caravan run --auto` guesses the modules a script needs from its use lines at the
# start of a line, on top of its =for cpanfile block; indented uses, require, POD, core modules
# and the script's own lib directory are left out. --write puts the guess into the block.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $probe = 'print eval { require Try::Tiny; 1 } ? "Try::Tiny\n" : "no Try::Tiny\n"; '
  . 'print eval { require Class::Tiny; 1 } ? "Class::Tiny\n" : "no Class::Tiny\n";';

my $app = cli(clean => 1);
$app->dir->child("lib/My")->mkpath; $app->write_file("lib/My/Local.pm", "package My::Local; 1;\n");
$app->write_file("app.pl", <<"EOF2");
#!/usr/bin/env perl
# an app
use strict;
use List::Util qw(sum);
use FindBin;
use lib "\$FindBin::Bin/lib";
use My::Local;
use Try::Tiny 0.30;
my \$ok = eval { require Class::Tiny; 1 };
if (\$^O eq 'MSWin32') {
    use if \$^O eq 'MSWin32', 'Win32::Console::ANSI';
}

=head1 SYNOPSIS

use Not::In::Pod;

=cut

$probe
EOF2
$app->run("run", "--auto", "app.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny\nno Class::Tiny\n", "the use line's module, not the optional one";
like $app->stderr, qr/^caravan run --auto: app\.pl uses Try::Tiny>=0\.30$/m, "a new environment lists what it found: not the indented use, POD, core or lib/";

$app->run("run", "--auto", "app.pl");
is $app->stdout, "Try::Tiny\nno Class::Tiny\n";
is $app->stderr, "", "a second run uses the cached environment and says nothing";

$app->run("run", "--auto", "--with", "Class::Tiny", "app.pl");
is $app->stdout, "Try::Tiny\nClass::Tiny\n", "--with adds an optional module";

# --with wins too: its version stays
$app->write_file("pin.pl", "use Try::Tiny;\nprint \"\$Try::Tiny::VERSION\\n\";\n");
$app->run("run", "--auto", "--with", "Try::Tiny==0.31", "pin.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "0.31\n", "--with's version of a module the script uses";

# a block wins: the scan adds only what it doesn't name
$app->write_file("block.pl", "=for cpanfile\nTry::Tiny==0.31\n=cut\nuse Try::Tiny;\nuse Class::Tiny;\nprint \"\$Try::Tiny::VERSION\\n\";\n");
$app->run("run", "--auto", "block.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "0.31\n", "the block's version of a module it names";
like $app->stderr, qr/block\.pl uses Class::Tiny$/m, "the scan adds the rest";

# --write: the guess goes into the block, and the script doesn't run
$app->write_file("w.pl", "#!/usr/bin/env perl\nuse Try::Tiny;\n$probe\n");
$app->run("run", "--auto", "--write", "w.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "", "--write doesn't run the script";
like $app->stderr, qr/added Try::Tiny to w\.pl's =for cpanfile block/;
my $written = "#!/usr/bin/env perl\n=for cpanfile\nTry::Tiny\n=cut\n\nuse Try::Tiny;\n$probe\n";
is $app->dir->child("w.pl")->slurp, $written, "a new block after the #! line";
$app->run("run", "--auto", "--write", "w.pl");
is $app->exit_code, 0;
like $app->stderr, qr/nothing to write/, "again: nothing to add";
is $app->dir->child("w.pl")->slurp, $written, "and the script stays as it is";
$app->run("run", "w.pl");
is $app->stdout, "Try::Tiny\nno Class::Tiny\n", "the written block runs without --auto";
$app->run("run", "--auto", "--write", "w.pl", "arg");
is $app->exit_code, 2, "--write takes just the script";

# a misspelled module stops the run
$app->write_file("typo.pl", "use Try::Tinyy;\n");
$app->run("run", "--auto", "typo.pl");
isnt $app->exit_code, 0;
like $app->stderr, qr/Try::Tinyy isn't on CPAN/;

$app->run("run", "--write", "w.pl");
is $app->exit_code, 2, "--write needs --auto";

done_testing;
