# caravan: `caravan run --auto` guesses the modules a script needs from its use lines at the
# start of a line, on top of its =for cpanfile block; indented uses, require, POD, core modules
# and the script's own lib directory are left out. --write puts the guess into the block;
# --dry-run only prints it.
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

# -M on the command line: with -e, or before a script (whose block still counts)
$app->run("run", "--auto", "-MClass::Tiny", "-e", 'print "$Class::Tiny::VERSION\n"');
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^\d/, "-M's module, with -e";
like $app->stderr, qr/the command line uses Class::Tiny$/m;
$app->write_file("m.pl", "=for cpanfile\nTry::Tiny==0.30\n=cut\nuse Try::Tiny;\nprint \"\$Try::Tiny::VERSION \$Class::Tiny::VERSION\\n\";\n");
$app->run("run", "--auto", "-MClass::Tiny", "m.pl");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^0\.30 \d/, "-M's module and the script's block";
$app->run("run", "--auto", "-e", 'use Class::Tiny; print "$Class::Tiny::VERSION\n"');
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^\d/, "-e code's use statements";
$app->run("run", "--auto", "--dry-run", "-E", 'use Class::Tiny; use Try::Tiny; say 1');
is $app->stdout, "caravan run --auto: the command line uses Class::Tiny, Try::Tiny\n", "each statement of -E code";
$app->run("run", "--auto", "-MCwd", "-e", "1");
is $app->exit_code, 0, "a core -M module installs nothing" or diag $app->stderr;

# with -M before the script, the block's relative sources are still beside the script
my $dist = $app->dir->child("sub/src/lib/Caravan/Test");
$dist->mkpath;
$dist->child("Src.pm")->spew(qq{package Caravan::Test::Src;\nour \$VERSION = "1";\n1;\n});
$app->write_file("sub/src/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Src", VERSION_FROM => "lib/Caravan/Test/Src.pm");\n});
$app->write_file("sub/src/META.json", qq({"name":"Caravan-Test-Src","version":"1","meta-spec":{"version":2},"provides":{"Caravan::Test::Src":{"file":"lib/Caravan/Test/Src.pm","version":"1"}}}\n));
$app->write_file("sub/s.pl", "=for cpanfile\nrequires 'Caravan::Test::Src', url => 'src';\n=cut\nuse Caravan::Test::Src;\nprint \"\$Caravan::Test::Src::VERSION\\n\";\n");
$app->run("run", "--auto", "-MCwd", "sub/s.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "1\n", "a relative source beside the script, after -MCwd";

# a caravan #! tool with -M before it runs once, as perl's main program, with the module loaded
$app->write_file("tool.pl", "#!/usr/bin/env -S caravan run --script\nprint \"tool \", (\$INC{'Cwd.pm'} ? 'Cwd' : 'no Cwd'), \" \$0\\n\";\n");
chmod 0755, $app->dir->child("tool.pl");
$app->run("run", "--auto", "-MCwd", "./tool.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "tool Cwd ./tool.pl\n", "-M's module, and perl doesn't hand the #! line back";

# a block wins: the scan adds only what it doesn't name
$app->write_file("block.pl", "=for cpanfile\nTry::Tiny==0.31\n=cut\nuse Try::Tiny;\nuse Class::Tiny;\nprint \"\$Try::Tiny::VERSION\\n\";\n");
$app->run("run", "--auto", "block.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "0.31\n", "the block's version of a module it names";
like $app->stderr, qr/block\.pl also uses Class::Tiny, beyond its =for cpanfile block$/m, "the scan adds the rest, and says so";

# --dry-run: the guess, and nothing installed, run or written
$app->write_file("d.pl", "use Class::Tiny;\nuse Try::Tiny;\nprint \"ran\\n\";\n");
$app->run("run", "--auto", "--dry-run", "--with", "Try::Tiny", "d.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "caravan run --auto: d.pl also uses Class::Tiny, beyond --with\n", "--dry-run prints the guess, less --with's modules, and doesn't run the script";
$app->run("run", "--auto", "--with", "Try::Tiny", "d.pl");
is $app->stdout, "ran\n";
like $app->stderr, qr/d\.pl also uses Class::Tiny, beyond --with$/m, "a real run makes the environment: --dry-run didn't";
$app->run("run", "--auto", "--write", "--dry-run", "d.pl");
is $app->exit_code, 0;
is $app->stdout, "caravan run --auto --write: would add a =for cpanfile block to d.pl, with Class::Tiny, Try::Tiny\n=for cpanfile\nClass::Tiny\nTry::Tiny\n=cut\n", "--write --dry-run shows the block --write would write";
unlike $app->dir->child("d.pl")->slurp, qr/cpanfile/, "and doesn't write it";
$app->run("run", "--dry-run", "d.pl");
is $app->exit_code, 2, "--dry-run needs --auto";
$app->run("run", "--auto", "--write", "--dry-run", "--with", "Try::Tiny >= 0.30", "--with", "Class::Tiny\@git+https://example.com/Class-Tiny.git#v1", "d.pl");
is $app->exit_code, 2, "--write --dry-run takes what --write takes";
like $app->stderr, qr/add this to d\.pl's =for cpanfile block by hand:\nTry::Tiny>=0\.30\nrequires 'Class::Tiny', git => 'https:\/\/example\.com\/Class-Tiny\.git', ref => 'v1';$/m, "and says what to add to the block, as a block's lines";
$app->run("run", "--auto", "--dry-run", "--with", "Try::Tiny=0.31", "d.pl");
is $app->exit_code, 2, "a bad --with stops a dry run too";
$app->run("run", "--auto", "--dry-run", "-MClass::Tiny", "nope.pl");
is $app->exit_code, 2;
like $app->stderr, qr/nope\.pl isn't a file/, "a missing script, with -M";

# --write: the guess goes into the block, and the script doesn't run
$app->write_file("w.pl", "#!/usr/bin/env perl\nuse Try::Tiny;\n$probe\n");
$app->run("run", "--auto", "--write", "w.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "", "--write doesn't run the script";
like $app->stderr, qr/added a =for cpanfile block to w\.pl, with Try::Tiny$/m;
my $written = "#!/usr/bin/env perl\n=for cpanfile\nTry::Tiny\n=cut\n\nuse Try::Tiny;\n$probe\n";
is $app->dir->child("w.pl")->slurp, $written, "a new block after the #! line";
$app->run("run", "--auto", "--write", "w.pl");
is $app->exit_code, 0;
like $app->stderr, qr/nothing to write/, "again: nothing to add";
is $app->dir->child("w.pl")->slurp, $written, "and the script stays as it is";
$app->run("run", "w.pl");
is $app->stdout, "Try::Tiny\nno Class::Tiny\n", "the written block runs without --auto";
# an existing block: the new lines go at its end
$app->write_file("w2.pl", "=begin cpanfile\n\nTry::Tiny>=0.30\n\n=end cpanfile\n\n=cut\n\nuse Try::Tiny;\nuse Class::Tiny;\n");
$app->run("run", "--auto", "--write", "--dry-run", "w2.pl");
is $app->stdout, "caravan run --auto --write: would add Class::Tiny to w2.pl's =for cpanfile block\n=begin cpanfile\n\nTry::Tiny>=0.30\nClass::Tiny\n\n=end cpanfile\n", "--write --dry-run shows the whole block, with what's already in it";
$app->write_file("bom.pl", "\xEF\xBB\xBFuse Try::Tiny;\n");
$app->run("run", "--auto", "--write", "--dry-run", "bom.pl");
like $app->stdout, qr/\n=for cpanfile\nTry::Tiny\n=cut\n\z/, "a script with a byte order mark";
$app->write_file("empty.pl", "=begin cpanfile\n\n# none yet\n\n=end cpanfile\n\n=cut\n\nuse Try::Tiny;\n");
$app->run("run", "--auto", "--dry-run", "empty.pl");
is $app->stdout, "caravan run --auto: empty.pl uses Try::Tiny\n", "a block that names nothing";
$app->run("run", "--auto", "--write", "w2.pl");
like $app->stderr, qr/added Class::Tiny to w2\.pl's =for cpanfile block$/m;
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
